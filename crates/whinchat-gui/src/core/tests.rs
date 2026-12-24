//! Tests of the state and of the hub with fake backends that a test scripts.
//! Files only ever go to temporary directories.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use whinchat_protocol::option;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, Backend, BackendFactory, BoxFuture, BoxStream, Capabilities,
    ConnectionState, Conversation, ConversationId, ConversationKind, DataCategory, DataFlow,
    DataSheet, EndToEndInfo, Error, ErrorKind, Event, Mention, Message, MessageId, OutgoingMessage,
    Person, Presence, PrivacySettings, Reaction, ReactionAction, Result, SecurityInfo,
    SecurityPolicy, Sender, SignInMethod, SignInOutcome, SignInPrompt, TrafficRecord,
    TransportInfo, Verification, VerificationId,
};

use super::settings::{Settings, TempDir, temp_dir};
use super::state::{AccState, Init, State, conv_key, presence_from_name, presence_name};
use super::store::{AccountMeta, Area, StoreData};
use super::traffic::TrafficLog;
use super::{BackendInfo, Command, Core, CoreConfig, LocalPaths, Password, Snapshot};

mod ai;
mod bughunt;
mod cache;
mod calendar;
mod calendar_edit;
mod calls;
mod callsnet;
mod callui;
mod capsrefresh;
mod catchup;
mod comfort;
mod convo;
mod damaged;
mod devices;
mod e2e_calls;
mod e2emodel;
mod fault;
mod firststart;
mod focus;
mod keys;
mod markers;
mod media;
mod messaging;
mod mlsplain;
mod notify;
mod paging;
mod perf;
mod policy;
mod privlock;
mod process;
mod quick;
mod removal;
mod restore;
mod ringtone;
mod rules;
mod sandboxlist;
mod sched;
mod screen;
mod searchwho;
mod seclock;
mod settingsage;
mod settingsio;
mod spaces;
mod sso;
mod stepwise;
mod sync;
mod talk;
mod updates;
mod upgrade;
mod ux;
mod windows;

// ---- helpers ----

fn account(id: &str, name: &str) -> Account {
    Account {
        id: AccountId(id.into()),
        display_name: name.into(),
        kind: AccountKind::Personal,
        active: true,
    }
}

fn conv(id: &str, title: &str, at: Option<i64>) -> Conversation {
    Conversation {
        id: ConversationId(id.into()),
        title: title.into(),
        kind: ConversationKind::Direct,
        last_activity_ms: at,
        preview: None,
        muted: false,
        unread: 0,
    }
}

fn msg(conversation: &str, id: &str, text: &str, from_me: bool, at: i64) -> Message {
    Message {
        id: MessageId(id.into()),
        conversation: ConversationId(conversation.into()),
        sender: Sender {
            id: None,
            name: if from_me { "Demo Alpha" } else { "Demo Bravo" }.into(),
        },
        text: text.into(),
        sent_at_ms: Some(at),
        attachments: Vec::new(),
        from_me,
        ..Default::default()
    }
}

fn all_caps() -> Capabilities {
    Capabilities {
        calendar: true,
        calls: true,
        call_audio: true,
        call_video: true,
        call_screen_share: true,
        call_reoffer: true,
        reactions: true,
        attachments: true,
        read_receipts: true,
        typing_indicator: true,
        presence: true,
        link_previews: true,
        ..Capabilities::default()
    }
}

fn flow(feat: &str, optional: bool, third: bool) -> DataFlow {
    DataFlow {
        feature: feat.into(),
        hosts: vec![
            format!("{feat}.example.invalid"),
            "b.example.invalid".into(),
        ],
        categories: vec![DataCategory::Messages, DataCategory::Metadata],
        third_party: third,
        optional,
    }
}

fn sheet() -> DataSheet {
    DataSheet {
        backend: "corp".into(),
        flows: vec![
            flow("messages", false, false),
            flow(feature::GIFS, true, true),
            flow(feature::READ_RECEIPTS, true, false),
            flow(feature::CALENDAR, true, false),
            flow(feature::CALENDAR_SYNC, true, false),
            flow(feature::PRESENCE, true, false),
        ],
    }
}

fn info(secure: bool, pq: bool, e2e: bool) -> SecurityInfo {
    SecurityInfo {
        transport: TransportInfo {
            secure,
            tls_version: secure.then(|| "TLS 1.3".into()),
            key_exchange: secure.then(|| "X25519".into()),
            post_quantum: pq,
            host: "chat.example.invalid".into(),
        },
        end_to_end: EndToEndInfo {
            enabled: e2e,
            method: e2e.then(|| "MLS".into()),
            post_quantum: e2e && pq,
            verification: if e2e {
                Verification::Verified
            } else {
                Verification::NotApplicable
            },
        },
    }
}

fn record(t: i64, host: &str) -> TrafficRecord {
    TrafficRecord {
        time_ms: t,
        host: host.into(),
        feature: "messages".into(),
        category: DataCategory::Messages,
        bytes_out: 5,
        bytes_in: 7,
    }
}

// ---- the state ----

fn state() -> State {
    State::new(Init {
        backends: vec![BackendInfo::of("corp")],
        store: StoreData::default(),
        settings: &Settings::defaults(Some("en")),
        language: "en",
        theme: "system",
        accent: "",
        traffic: TrafficLog::default(),
    })
}

/// Adds a running account; returns its id.
fn add(s: &mut State, profile: &str, name: &str) -> String {
    let mut meta = AccountMeta::new("corp", profile);
    s.complete_meta(&mut meta, None, name);
    let key = meta.id.clone();
    assert!(s.add_slot(
        meta,
        account(&format!("{profile}-acct"), name),
        all_caps(),
        sheet()
    ));
    key
}

fn with_convs(s: &mut State, key: &str, list: Vec<Conversation>) {
    s.set_conversations(key, list);
}

fn two_accounts() -> (State, String, String) {
    let mut s = state();
    let a = add(&mut s, "p1", "Demo Alpha");
    let b = add(&mut s, "p2", "Demo Beta");
    with_convs(
        &mut s,
        &a,
        vec![conv("c1", "Old", Some(1_000)), conv("c2", "Never", None)],
    );
    with_convs(
        &mut s,
        &b,
        vec![
            conv("c1", "Newest", Some(9_000)),
            conv("c9", "Mid", Some(5_000)),
        ],
    );
    (s, a, b)
}

fn titles(s: &State) -> Vec<String> {
    s.conversation_rows().into_iter().map(|c| c.title).collect()
}

#[test]
fn conversations_of_all_accounts_merge_newest_first_and_ids_stay_unique() {
    let (s, a, b) = two_accounts();
    assert_eq!(titles(&s), ["Newest", "Mid", "Old", "Never"]);
    let rows = s.conversation_rows();
    assert_eq!(rows[0].account_id, b);
    assert_eq!(rows[2].account_id, a);
    assert_eq!(rows[0].conv_id, "c1");
    assert_eq!(rows[2].conv_id, "c1");
    assert_ne!(rows[0].key, rows[2].key, "the same raw id in two accounts");
    assert_eq!(rows[0].key, conv_key(&b, "c1"));
    // The badge data of the account is on the row.
    let acct = &s.accounts_rows()[1];
    assert_eq!(
        (
            rows[0].account_color.as_str(),
            rows[0].account_abbr.as_str(),
            rows[0].account_name.as_str()
        ),
        (acct.color.as_str(), acct.abbr.as_str(), acct.label.as_str())
    );
}

#[test]
fn areas_filter_the_list_and_deleting_one_unassigns_its_accounts() {
    let (mut s, a, b) = two_accounts();
    let work = s.create_area("Work", "area-w".into()).unwrap();
    let private = s.create_area("Private", "area-p".into()).unwrap();
    assert!(s.set_account_area(&a, &work));
    assert!(s.set_account_area(&b, &private));
    assert!(!s.set_account_area(&a, "area-nope"), "unknown area");
    s.select_area(&work);
    assert_eq!(titles(&s), ["Old", "Never"]);
    assert_eq!(s.snapshot().current_area, work);
    s.select_area(&private);
    assert_eq!(titles(&s), ["Newest", "Mid"]);
    // The virtual area shows everything, also unassigned accounts.
    assert!(s.set_account_area(&b, ""));
    s.select_area("");
    assert_eq!(titles(&s).len(), 4);
    s.select_area("area-nope");
    assert_eq!(s.snapshot().current_area, "");
    // Rename, then delete the selected area.
    assert!(s.rename_area(&work, "  Job  "));
    assert!(!s.rename_area(&work, " "));
    s.select_area(&work);
    assert!(s.delete_area(&work));
    assert_eq!(s.snapshot().current_area, "");
    assert_eq!(s.accounts_rows()[0].area_id, "");
    assert_eq!(s.areas_rows().len(), 1);
    assert!(!s.delete_area(&work));
    let rows = s.areas_rows();
    assert_eq!(
        (rows[0].area_id.as_str(), rows[0].account_count),
        ("area-p", 0)
    );
}

#[test]
fn areas_are_bounded_and_need_a_name() {
    let mut s = state();
    assert_eq!(s.create_area("  ", "a".into()), None);
    assert_eq!(s.create_area(&"x".repeat(49), "a".into()), None);
    for i in 0..super::store::MAX_AREAS {
        assert!(s.create_area("A", format!("a{i}")).is_some());
    }
    assert_eq!(s.create_area("A", "more".into()), None);
}

#[test]
fn the_person_owns_label_colour_and_abbreviation() {
    let mut s = state();
    let a = add(&mut s, "p1", "Ann Example <ann@contoso.example.invalid>");
    let row = s.accounts_rows().remove(0);
    assert_eq!((row.label.as_str(), row.abbr.as_str()), ("Contoso", "CO"));
    assert!(row.color.starts_with('#') && row.color.len() == 7);
    assert!(s.rename_account(&a, "  My work  "));
    assert!(s.set_account_color(&a, "#AABBCC"));
    assert!(s.set_account_abbr(&a, "mw"));
    let row = s.accounts_rows().remove(0);
    assert_eq!(
        (row.label.as_str(), row.color.as_str(), row.abbr.as_str()),
        ("My work", "#aabbcc", "MW")
    );
    assert_eq!(row.name, "Ann Example <ann@contoso.example.invalid>");
    assert!(!s.rename_account(&a, ""));
    assert!(!s.set_account_color(&a, "blue"));
    assert!(!s.set_account_abbr(&a, "toolong"));
    assert!(!s.rename_account("corp:nope", "x"));
    assert_eq!(s.accounts_rows()[0].label, "My work");
    // A second account gets another colour while the palette lasts.
    add(&mut s, "p2", "Ann Example <ann@contoso.example.invalid>");
    let rows = s.accounts_rows();
    assert_ne!(rows[0].color, rows[1].color);
}

#[test]
fn the_same_account_cannot_run_twice_but_two_of_a_backend_can() {
    let mut s = state();
    add(&mut s, "p1", "Demo Alpha");
    let mut dup = AccountMeta::new("corp", "p2");
    s.complete_meta(&mut dup, None, "x");
    assert!(!s.add_slot(dup, account("p1-acct", "x"), all_caps(), sheet()));
    add(&mut s, "p2", "Demo Beta");
    assert_eq!(s.slots.len(), 2);
    // The order of the accounts is the order of the store.
    let rows = s.accounts_rows();
    assert_eq!(
        (rows[0].account_id.as_str(), rows[1].account_id.as_str()),
        ("corp:p1", "corp:p2")
    );
}

#[test]
fn the_store_keeps_order_areas_and_choices_also_of_stopped_accounts() {
    let mut s = state();
    let a = add(&mut s, "p1", "Demo Alpha");
    let b = add(&mut s, "p2", "Demo Beta");
    let area = s.create_area("Work", "area-1".into()).unwrap();
    s.set_account_area(&b, &area);
    s.set_allow_unprotected(&a, true);
    let data = s.store_data();
    assert_eq!(
        data.accounts
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        [a.as_str(), b.as_str()]
    );
    assert_eq!(
        data.areas,
        [Area {
            id: area.clone(),
            name: "Work".into()
        }]
    );
    assert!(data.accounts[0].allow_unprotected);
    // A new state starts from it: accounts wait as stored profiles.
    let s2 = State::new(Init {
        backends: vec![],
        store: data.clone(),
        settings: &Settings::defaults(None),
        language: "en",
        theme: "system",
        accent: "",
        traffic: TrafficLog::default(),
    });
    assert_eq!(s2.stored_profiles("corp"), ["p1", "p2"]);
    assert_eq!(s2.store_data(), data);
}

#[test]
fn unread_sums_stop_at_the_largest_count_instead_of_wrapping() {
    let (mut s, a, b) = two_accounts();
    let mut c1 = conv("c1", "One", Some(1_000));
    c1.unread = u32::MAX;
    let mut c2 = conv("c2", "Two", Some(900));
    c2.unread = 1;
    s.set_conversations(&a, vec![c1, c2]);
    let mut c3 = conv("c3", "Three", Some(800));
    c3.unread = 1;
    s.set_conversations(&b, vec![c3]);
    assert_eq!(s.unread_total(), u32::MAX);
    assert_eq!(s.snapshot().all_unread, u32::MAX);
    let row = s
        .accounts_rows()
        .into_iter()
        .find(|r| r.account_id == a)
        .unwrap();
    assert_eq!(row.unread, u32::MAX);
}

#[test]
fn unread_counts_from_the_backend_events_and_the_selection() {
    let (mut s, a, b) = two_accounts();
    let mut c = conv("c1", "Old", Some(1_000));
    c.unread = 3;
    let mut muted = conv("c2", "Quiet", Some(900));
    muted.unread = 5;
    muted.muted = true;
    s.set_conversations(&a, vec![c, muted]);
    let row = |s: &State, key: &str| {
        s.accounts_rows()
            .into_iter()
            .find(|r| r.account_id == key)
            .unwrap()
    };
    assert_eq!(row(&s, &a).unread, 3, "muted conversations do not count");
    assert_eq!(s.snapshot().all_unread, 3);
    // A message of someone else counts while the backend sends no unread events.
    s.apply_event(&b, Event::Message(msg("c1", "m1", "hi", false, 20_000)));
    s.apply_event(&b, Event::Message(msg("c1", "m2", "mine", true, 20_001)));
    assert_eq!(row(&s, &b).unread, 1);
    // Once the backend reports unread counts, messages stop counting by themselves.
    s.apply_event(
        &b,
        Event::Unread {
            conversation: ConversationId("c9".into()),
            count: 4,
        },
    );
    s.apply_event(&b, Event::Message(msg("c9", "m3", "x", false, 20_002)));
    assert_eq!(row(&s, &b).unread, 1 + 4);
    // Selecting zeroes it locally and a later list keeps it at zero.
    assert!(s.select(&a, "c1").is_some());
    assert_eq!(row(&s, &a).unread, 0);
    let mut again = conv("c1", "Old", Some(1_000));
    again.unread = 3;
    s.set_conversations(&a, vec![again]);
    assert_eq!(row(&s, &a).unread, 0, "the selected conversation is read");
    s.apply_event(
        &b,
        Event::Unread {
            conversation: ConversationId("c9".into()),
            count: 0,
        },
    );
    assert_eq!(row(&s, &b).unread, 1);
    // Per area.
    let w = s.create_area("W", "area-w".into()).unwrap();
    s.set_account_area(&b, &w);
    assert_eq!(s.areas_rows()[0].unread, 1);
}

#[test]
fn select_loads_the_history_in_order_and_ignores_unknown_or_old_answers() {
    let (mut s, a, _b) = two_accounts();
    assert!(s.select(&a, "nope").is_none());
    assert!(s.select("corp:nope", "c1").is_none());
    let job = s.select(&a, "c1").unwrap();
    assert_eq!(job.account.0, "p1-acct");
    let snap = s.snapshot();
    assert_eq!(
        (
            snap.current_key.as_str(),
            snap.current_account_id.as_str(),
            snap.current_conv_id.as_str(),
            snap.current_title.as_str()
        ),
        (conv_key(&a, "c1").as_str(), a.as_str(), "c1", "Old")
    );
    s.set_history(
        &a,
        &ConversationId("c2".into()),
        &[msg("c2", "x", "other", false, 1)],
    );
    assert!(
        s.message_rows().is_empty(),
        "history of another conversation"
    );
    s.set_history(
        &a,
        &job.conversation,
        &[
            msg("c1", "m1", "one", false, 10),
            msg("c1", "m2", "two", true, 20),
        ],
    );
    let rows = s.message_rows();
    assert_eq!(
        rows.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["one", "two"]
    );
    // Deselect.
    assert!(s.select(&a, "").is_none());
    assert_eq!(s.snapshot().current_key, "");
    assert!(s.message_rows().is_empty());
}

#[test]
fn the_composer_sends_as_the_account_of_the_conversation() {
    let (mut s, _a, b) = two_accounts();
    s.select(&b, "c1").unwrap();
    let job = s.begin_send(&b, "c1", "  hello  ").unwrap();
    assert_eq!(
        (
            job.account_key.as_str(),
            job.account.0.as_str(),
            job.text.as_str()
        ),
        (b.as_str(), "p2-acct", "hello")
    );
    let m = &s.message_rows()[0];
    assert!(m.pending && m.from_me && m.sender == "Demo Beta");
    assert!(s.begin_send(&b, "c1", "   ").is_none());
}

#[test]
fn echo_before_the_answer_and_failure() {
    let (mut s, a, _) = two_accounts();
    s.select(&a, "c1").unwrap();
    let job = s.begin_send(&a, "c1", "hello").unwrap();
    s.apply_event(&a, Event::Message(msg("c1", "real", "hello", true, 99)));
    s.finish_send(&job.local_id, Ok(()));
    assert_eq!(s.message_rows().len(), 1);
    let job = s.begin_send(&a, "c1", "again").unwrap();
    s.finish_send(&job.local_id, Err(ErrorKind::Network));
    let last = s.message_rows().pop().unwrap();
    assert!(last.failed && !last.pending);
    assert_eq!(
        s.snapshot().error_text,
        "The service could not be reached. Check your connection."
    );
    // A failed message is not mistaken for an echo.
    s.apply_event(&a, Event::Message(msg("c1", "real2", "again", true, 100)));
    assert_eq!(s.message_rows().len(), 3);
}

#[test]
fn messages_of_another_conversation_bump_the_list_not_the_history() {
    let (mut s, a, b) = two_accounts();
    s.select(&a, "c1").unwrap();
    let applied = s.apply_event(
        &b,
        Event::Message(msg("c1", "m", "Hello there", false, 50_000)),
    );
    assert!(!applied.reload);
    assert!(s.message_rows().is_empty());
    assert_eq!(titles(&s)[0], "Newest");
    let row = s
        .conversation_rows()
        .into_iter()
        .find(|r| r.account_id == b && r.conv_id == "c1")
        .unwrap();
    assert_eq!(
        (row.preview.as_str(), row.last_activity_ms),
        ("Hello there", 50_000)
    );
    let unknown = s.apply_event(&b, Event::Message(msg("zz", "m", "x", false, 1)));
    assert!(unknown.reload, "an unknown conversation reloads the list");
}

#[test]
fn security_levels_come_only_from_what_the_backend_reported() {
    let (mut s, a, _) = two_accounts();
    let row = |s: &State| s.accounts_rows().remove(0);
    assert_eq!(row(&s).level, "unknown");
    assert!(s.conversation_rows().iter().all(|c| c.level == "unknown"));
    s.set_security(&a, None, info(true, false, false));
    assert_eq!(row(&s).level, "encrypted");
    let c1 = |s: &State| {
        s.conversation_rows()
            .into_iter()
            .find(|c| c.account_id == a && c.conv_id == "c1")
            .unwrap()
    };
    assert_eq!(c1(&s).level, "encrypted", "falls back to the account");
    s.set_security(&a, Some("c1"), info(true, true, true));
    assert_eq!(c1(&s).level, "quantum");
    s.set_security(&a, Some("c1"), info(true, false, true));
    assert_eq!(c1(&s).level, "e2e");
    s.select(&a, "c1").unwrap();
    assert_eq!(s.snapshot().current_level, "e2e");
    s.clear_security(&a);
    assert_eq!(
        c1(&s).level,
        "unknown",
        "a reconnect forgets all that was known"
    );
    s.set_security(&a, None, info(false, false, false));
    assert_eq!(row(&s).level, "unprotected");
}

#[test]
fn a_blocked_account_is_unprotected_with_an_error_and_no_conversations() {
    let (mut s, a, b) = two_accounts();
    s.set_security(&a, None, info(true, true, true));
    s.select(&a, "c1").unwrap();
    s.account_failed(&a, ErrorKind::InsecureConnection);
    let row = s.accounts_rows().remove(0);
    assert_eq!(
        (row.state.as_str(), row.level.as_str()),
        ("blocked", "unprotected")
    );
    assert_eq!(
        row.error_text,
        "This connection is not protected, so it was blocked. You can allow it in the account settings."
    );
    assert!(s.conversation_rows().iter().all(|c| c.account_id == b));
    assert_eq!(s.snapshot().current_key, "", "the selection went with it");
    assert_eq!(
        s.snapshot().error_text,
        "",
        "no global error for a policy block"
    );
    let d: serde_json::Value = serde_json::from_str(&s.security_details(&a, "")).unwrap();
    assert_eq!(
        (d["known"].clone(), d["level"].clone()),
        (false.into(), "unprotected".into())
    );
    assert!(d["transport"].is_null() && d["e2e"].is_null());
}

#[test]
fn security_details_show_what_was_reported_and_the_policy() {
    let (mut s, a, _) = two_accounts();
    let d: serde_json::Value = serde_json::from_str(&s.security_details(&a, "")).unwrap();
    assert_eq!(
        (d["known"].clone(), d["level"].clone()),
        (false.into(), "unknown".into())
    );
    assert!(d["transport"].is_null());
    s.set_security(&a, None, info(true, true, false));
    s.set_security(&a, Some("c1"), info(true, true, true));
    s.set_allow_unprotected(&a, true);
    s.require_quantum_safe = true;
    let acct: serde_json::Value = serde_json::from_str(&s.security_details(&a, "")).unwrap();
    assert_eq!(acct["level"], "encrypted");
    assert_eq!(acct["transport"]["tlsVersion"], "TLS 1.3");
    assert_eq!(acct["transport"]["host"], "chat.example.invalid");
    assert_eq!(acct["transport"]["postQuantum"], true);
    assert_eq!(acct["e2e"]["enabled"], false);
    assert!(acct["e2e"]["method"].is_null());
    assert_eq!(acct["e2e"]["verification"], "notApplicable");
    assert_eq!(acct["policy"]["allowUnprotected"], true);
    assert_eq!(acct["policy"]["requireQuantumSafe"], true);
    let conv: serde_json::Value = serde_json::from_str(&s.security_details(&a, "c1")).unwrap();
    assert_eq!(
        (
            conv["level"].clone(),
            conv["e2e"]["method"].clone(),
            conv["e2e"]["verification"].clone()
        ),
        ("quantum".into(), "MLS".into(), "verified".into())
    );
    assert_eq!(s.security_details("corp:nope", ""), "{}");
}

#[test]
fn the_data_sheet_reflects_the_privacy_settings_and_only_optional_features_toggle() {
    let (mut s, a, _) = two_accounts();
    s.set_sheet_account(&a);
    let rows = s.sheet_rows();
    // messages, gifs, read receipts, calendar, calendar mirroring, presence
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0].hosts, "messages.example.invalid, b.example.invalid");
    assert_eq!(rows[0].categories, "messages,metadata");
    assert!(rows[1].third_party && rows[1].optional && rows[1].enabled);
    assert!(
        s.set_feature_enabled(&a, "messages", false).is_none(),
        "not optional"
    );
    assert!(s.set_feature_enabled(&a, "unknown", false).is_none());
    assert!(
        s.set_feature_enabled("corp:nope", feature::GIFS, false)
            .is_none()
    );
    let pushed = s.set_feature_enabled(&a, feature::GIFS, false).unwrap();
    assert!(pushed.disabled_features.contains(feature::GIFS));
    assert!(!s.sheet_rows()[1].enabled);
    // Read receipts are a flag of their own.
    let pushed = s
        .set_feature_enabled(&a, feature::READ_RECEIPTS, false)
        .unwrap();
    assert!(!pushed.read_receipts && !s.sheet_rows()[2].enabled);
    assert!(!s.accounts_rows()[0].read_receipts);
    s.set_feature_enabled(&a, feature::GIFS, true).unwrap();
    assert!(s.sheet_rows()[1].enabled);
    s.set_sheet_account("corp:nope");
    assert!(s.sheet_rows().is_empty());
    assert_eq!(s.snapshot().data_sheet_account, "");
}

/// Matrix with read receipts off still sends a private receipt and the read marker to the
/// homeserver: its read-receipts row says so instead of "nothing is sent". No other row and no
/// other backend gets that note.
#[test]
fn the_matrix_read_receipts_row_says_the_homeserver_keeps_the_read_position() {
    let mut s = state();
    let mut meta = AccountMeta::new("matrix", "m1");
    s.complete_meta(&mut meta, None, "Demo Matrix");
    let m = meta.id.clone();
    let matrix = DataSheet {
        backend: "matrix".into(),
        ..sheet()
    };
    assert!(s.add_slot(meta, account("m1-acct", "Demo Matrix"), all_caps(), matrix));
    let c = add(&mut s, "p1", "Demo Alpha");
    s.set_sheet_account(&m);
    let notes: Vec<(String, &str)> = s
        .sheet_rows()
        .into_iter()
        .map(|r| (r.feature, r.note))
        .filter(|(_, n)| !n.is_empty())
        .collect();
    assert_eq!(
        notes,
        [(
            feature::READ_RECEIPTS.to_string(),
            "sheet-note-matrix-read-receipts"
        )]
    );
    s.set_sheet_account(&c);
    assert!(s.sheet_rows().iter().all(|r| r.note.is_empty()));
}

#[test]
fn external_content_is_unlocked_per_message_in_memory() {
    let (mut s, a, _) = two_accounts();
    assert!(s.load_external_on_click, "the default is: only on click");
    assert!(!s.external_allowed(&a, "c1", "m1"));
    s.select(&a, "c1").unwrap();
    s.set_history(
        &a,
        &ConversationId("c1".into()),
        &[
            msg("c1", "m1", "x", false, 1),
            msg("c1", "m2", "y", false, 2),
        ],
    );
    s.unlock_external(&a, "c1", "m1");
    assert!(s.external_allowed(&a, "c1", "m1") && !s.external_allowed(&a, "c1", "m2"));
    let rows = s.message_rows();
    assert!(rows[0].external_unlocked && !rows[1].external_unlocked);
    s.load_external_on_click = false;
    assert!(s.external_allowed(&a, "c1", "m2"));
    s.load_external_on_click = true;
    s.unlock_external("corp:nope", "c1", "m9");
    assert!(
        !s.external_allowed("corp:nope", "c1", "m9"),
        "no such account"
    );
    s.remove_slot(&a);
    assert!(
        !s.external_allowed(&a, "c1", "m1"),
        "forgotten with the account"
    );
}

#[test]
fn traffic_rows_are_newest_first_and_go_with_the_account() {
    let (mut s, a, b) = two_accounts();
    s.apply_event(&a, Event::Traffic(record(10, "one.example.invalid")));
    let applied = s.apply_event(&b, Event::Traffic(record(20, "two.example.invalid")));
    assert_eq!(applied.traffic.unwrap().host, "two.example.invalid");
    let rows = s.traffic_rows();
    assert_eq!(
        rows.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(),
        ["two.example.invalid", "one.example.invalid"]
    );
    assert_eq!(
        (
            rows[0].account_id.as_str(),
            rows[0].category.as_str(),
            rows[0].bytes_out,
            rows[0].bytes_in
        ),
        (b.as_str(), "messages", 5, 7)
    );
    assert_eq!(rows[0].account_label, s.accounts_rows()[1].label);
    s.remove_slot(&a);
    assert_eq!(s.traffic_rows().len(), 1);
    s.clear_traffic();
    assert!(s.traffic_rows().is_empty());
}

#[test]
fn capabilities_and_presence_follow_the_selected_conversations_account() {
    let mut s = state();
    let a = add(&mut s, "p1", "Demo Alpha");
    let mut meta = AccountMeta::new("corp", "p2");
    s.complete_meta(&mut meta, None, "Demo Beta");
    let caps = Capabilities {
        calendar: false,
        calls: false,
        presence: true,
        ..all_caps()
    };
    s.add_slot(meta, account("p2-acct", "Demo Beta"), caps, sheet());
    let b = "corp:p2".to_string();
    s.set_conversations(&a, vec![conv("c1", "A", Some(1))]);
    s.set_conversations(&b, vec![conv("c1", "B", Some(2))]);
    s.set_presence(&a, Presence::Busy);
    s.set_presence(&b, Presence::Away);
    assert_eq!(s.snapshot().current_caps, [false; 8]);
    assert_eq!(
        s.snapshot().presence,
        "busy",
        "no selection: the first account"
    );
    s.select(&a, "c1").unwrap();
    assert_eq!(s.snapshot().current_caps, [true; 8]);
    s.select(&b, "c1").unwrap();
    let snap = s.snapshot();
    assert_eq!(
        snap.current_caps,
        [false, false, true, true, true, true, true, true]
    );
    assert_eq!(snap.presence, "away");
    assert_eq!(snap.current_account_state, "connecting");
    let rows = s.accounts_rows();
    assert_eq!(
        (rows[0].presence.as_str(), rows[1].presence.as_str()),
        ("busy", "away")
    );
    assert!(rows[0].caps[0] && !rows[1].caps[0]);
}

#[test]
fn the_connection_banner_follows_all_accounts() {
    let (mut s, a, b) = two_accounts();
    assert_eq!(s.snapshot().connection, "offline");
    s.apply_event(&a, Event::Connection(ConnectionState::Reconnecting));
    assert_eq!(s.snapshot().connection, "reconnecting");
    s.apply_event(&b, Event::Connection(ConnectionState::Connected));
    assert_eq!(s.snapshot().connection, "connected");
    s.set_accounts_state(&b, AccState::Offline);
    assert_eq!(s.snapshot().connection, "reconnecting");
}

#[test]
fn language_theme_and_texts() {
    let mut s = state();
    // QML's `App.revision` starts at 0: the first snapshot must change it, or bindings made
    // before it (the help's "What's new") keep the language of no language at all.
    assert_eq!(s.snapshot().revision, 1);
    assert_eq!(s.tr("presence-dnd", None), "Do not disturb");
    s.set_language("de");
    assert_eq!(s.tr("presence-dnd", None), "Nicht stören");
    assert_eq!(s.snapshot().revision, 2);
    s.set_theme("dark");
    assert_eq!(s.snapshot().theme, "dark");
    assert_eq!(s.snapshot().accent, "");
    s.set_accent("#3a6593");
    assert_eq!(s.snapshot().accent, "#3a6593");
    assert_eq!(s.tr("no-such-key", None), "no-such-key");
    for p in ["available", "busy", "dnd", "away", "brb", "offline"] {
        assert_eq!(presence_name(presence_from_name(p).unwrap()), p);
    }
    assert!(presence_from_name("auto").is_none() && presence_from_name("x").is_none());
}

#[test]
fn the_notes_chat_has_a_translated_title() {
    let mut s = state();
    let a = add(&mut s, "p1", "Demo Alpha");
    let mut notes = conv("n1", "", Some(1));
    notes.kind = ConversationKind::Notes;
    s.set_conversations(&a, vec![notes]);
    s.select(&a, "n1").unwrap();
    assert_eq!(s.snapshot().current_title, "Notes");
    s.set_language("de");
    assert_ne!(s.snapshot().current_title, "Notes");
    assert_eq!(s.conversation_rows()[0].title, s.snapshot().current_title);
}

#[test]
fn the_fresh_state_has_the_contracts_defaults() {
    let snap = state().snapshot();
    assert!(!snap.signed_in && !snap.busy && snap.error_text.is_empty());
    assert_eq!(
        (
            snap.presence.as_str(),
            snap.connection.as_str(),
            snap.sign_in_state.as_str()
        ),
        ("unknown", "offline", "idle")
    );
    assert_eq!(
        (
            snap.current_area.as_str(),
            snap.current_key.as_str(),
            snap.current_level.as_str()
        ),
        ("", "", "unknown")
    );
    assert!(
        snap.load_external_on_click
            && !snap.require_quantum_safe
            && !snap.notification_hide_content
    );
    assert_eq!(
        snap.backends_json,
        r#"[{"experimental":false,"id":"corp","kinds":["work","personal"],"needsPassword":false,"needsServer":false,"stepwise":false}]"#
    );
    assert_eq!(snap.all_unread, 0);
}

#[test]
fn reset_returns_to_the_first_run_state() {
    let (mut s, a, _) = two_accounts();
    s.create_area("W", "area-w".into());
    s.select(&a, "c1").unwrap();
    s.apply_event(&a, Event::Traffic(record(1, "h.example.invalid")));
    s.load_external_on_click = false;
    s.reset(&Settings::defaults(Some("de")));
    let snap = s.snapshot();
    assert!(!snap.signed_in && snap.language == "de" && snap.load_external_on_click);
    assert!(
        s.areas_rows().is_empty()
            && s.traffic_rows().is_empty()
            && s.store_data() == StoreData::default()
    );
    assert!(
        snap.backends_json.contains("corp"),
        "the known backends stay"
    );
}

// ---- the fake backend ----

/// Prepares a new fake instance.
type Setup = Box<dyn Fn(&Fake) + Send>;

type Gate<T> = Mutex<Option<oneshot::Receiver<T>>>;

struct Fake {
    profile: String,
    accounts: Mutex<std::result::Result<Vec<Account>, ErrorKind>>,
    convs: Mutex<Vec<Conversation>>,
    history: Mutex<HashMap<String, Vec<Message>>>,
    send_result: Mutex<Option<ErrorKind>>,
    send_gate: Gate<()>,
    /// Holds the next `send_message_with` until opened.
    send_with_gate: Gate<()>,
    /// Held by the first call of the call it is named for, until opened.
    messages_gate: Gate<()>,
    events_gate: Gate<()>,
    policy_gate: Gate<()>,
    accounts_gate: Gate<()>,
    messages_error: Mutex<Option<ErrorKind>>,
    convs_error: Mutex<Option<ErrorKind>>,
    search_error: Mutex<Option<ErrorKind>>,
    sign_out_error: Mutex<Option<ErrorKind>>,
    privacy_error: Mutex<Option<ErrorKind>>,
    /// What `set_muted` fails with instead of success.
    muted_error: Mutex<Option<ErrorKind>>,
    /// What `set_presence` fails with instead of success.
    presence_error: Mutex<Option<ErrorKind>>,
    presence: Mutex<Presence>,
    calls: Mutex<Vec<String>>,
    events_tx: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    prompt: Mutex<SignInPrompt>,
    begin_error: Mutex<Option<ErrorKind>>,
    complete_gate: Gate<std::result::Result<Account, ErrorKind>>,
    /// The (user, password) pairs `sign_in_with_password` was given.
    passwords: Mutex<Vec<(String, String)>>,
    /// What `continue_sign_in` answers, one per call; an empty script is `Unsupported`.
    steps: Mutex<std::collections::VecDeque<std::result::Result<SignInOutcome, ErrorKind>>>,
    /// The (step, input) pairs `continue_sign_in` was given (the call log never holds the input).
    inputs: Mutex<Vec<(String, String)>>,
    /// What the verification methods fail with instead of success.
    verification_error: Mutex<Option<ErrorKind>>,
    /// The people `list_members` knows, the key backup state and the key it hands out.
    members: Mutex<Vec<whinchat_protocol::Member>>,
    /// Whether `list_members_cut` says the list was cut.
    members_cut: std::sync::atomic::AtomicBool,
    backup: Mutex<whinchat_protocol::KeyBackupState>,
    /// What the spaces methods and the sign-in options answer, and the loopback address
    /// `begin_sso_sign_in` was given.
    spaces: Mutex<Vec<whinchat_protocol::Space>>,
    space_rooms: Mutex<Vec<whinchat_protocol::SpaceRoom>>,
    sso_options: Mutex<whinchat_protocol::SsoOptions>,
    sso_redirect: Mutex<Option<String>>,
    /// What the call methods answer: the count of calls made, what `send_call_signal` was given,
    /// and the error they fail with instead.
    call_seq: Mutex<u32>,
    signals_out: Mutex<Vec<whinchat_protocol::CallSignal>>,
    /// The same signals with the participant they were sent for.
    signals_peers: Mutex<Vec<(String, whinchat_protocol::CallSignal)>>,
    /// While set, `send_call_signal` refuses every offer after the first one of the call.
    refuse_reoffer: std::sync::atomic::AtomicBool,
    /// What `call_ice_servers` answers (default: one STUN server).
    ice: Mutex<Vec<whinchat_protocol::IceServer>>,
    call_error: Mutex<Option<ErrorKind>>,
    caps: Mutex<Capabilities>,
    /// Plays a backend behind IPC: the capabilities it reports until `refresh_capabilities` is
    /// called (`Capabilities::default()` before the handshake). `None` answers `caps` live.
    caps_snapshot: Mutex<Option<Capabilities>>,
    /// Security info by conversation (`None` is the connection).
    security: Mutex<HashMap<Option<String>, SecurityInfo>>,
    policy: Mutex<SecurityPolicy>,
    policies: Mutex<Vec<SecurityPolicy>>,
    privacy: Mutex<Vec<PrivacySettings>>,
    /// Refuses the connection unless the policy allows unprotected ones.
    unprotected: Mutex<bool>,
    /// What the message functions answer with instead of success.
    action_error: Mutex<Option<ErrorKind>>,
    /// People `search_people` knows.
    people: Mutex<Vec<Person>>,
    /// Held by the first search until opened.
    people_gate: Gate<()>,
    /// Held by the first `start_call` / `accept_call` / `hangup` until opened (a slow server).
    start_gate: Gate<()>,
    accept_gate: Gate<()>,
    hangup_gate: Gate<()>,
    /// The bytes of the attachments by id; every chunk of a download waits `chunk_wait`.
    files: Mutex<HashMap<String, Vec<u8>>>,
    chunk_wait: Mutex<Duration>,
    /// The uploads the backend was given: name, size and whether it came inline.
    uploads: Mutex<Vec<(String, u64, bool)>>,
    /// The voice details of the uploads that carried them (tests/media.rs).
    voices: Mutex<Vec<(String, whinchat_protocol::VoiceMeta)>>,
    /// The account's calendar (tests/calendar.rs); the capabilities say whether it is offered.
    cal: Arc<super::calendar::fake::Fake>,
    /// The messages `list_pinned` answers with (tests/convo.rs).
    pinned: Mutex<Vec<Message>>,
}

impl Fake {
    fn new(profile: &str, signed_in: bool) -> Arc<Self> {
        let name = format!("Demo {profile}");
        Arc::new(Self {
            profile: profile.into(),
            accounts: Mutex::new(if signed_in {
                Ok(vec![account(&format!("{profile}-acct"), &name)])
            } else {
                Err(ErrorKind::NotSignedIn)
            }),
            convs: Mutex::new(vec![
                conv("c1", "Demo Bravo", Some(1_000)),
                conv("c2", "Demo Charlie", Some(3_000)),
            ]),
            history: Mutex::new(HashMap::from([(
                "c1".to_string(),
                vec![
                    msg("c1", "m1", "one", false, 10),
                    msg("c1", "m2", "two", true, 20),
                ],
            )])),
            send_result: Mutex::new(None),
            send_gate: Mutex::new(None),
            send_with_gate: Mutex::new(None),
            messages_gate: Mutex::new(None),
            events_gate: Mutex::new(None),
            policy_gate: Mutex::new(None),
            accounts_gate: Mutex::new(None),
            messages_error: Mutex::new(None),
            convs_error: Mutex::new(None),
            search_error: Mutex::new(None),
            sign_out_error: Mutex::new(None),
            privacy_error: Mutex::new(None),
            muted_error: Mutex::new(None),
            presence_error: Mutex::new(None),
            presence: Mutex::new(Presence::Busy),
            calls: Mutex::new(Vec::new()),
            events_tx: Mutex::new(None),
            prompt: Mutex::new(SignInPrompt {
                id: 7,
                method: SignInMethod::DeviceCode,
                url: "https://sign-in.example/device".into(),
                user_code: Some("ABCD-1234".into()),
                expires_in_secs: Some(60),
                needs_response: false,
                hint: String::new(),
            }),
            begin_error: Mutex::new(None),
            complete_gate: Mutex::new(None),
            passwords: Mutex::new(Vec::new()),
            steps: Mutex::new(std::collections::VecDeque::new()),
            inputs: Mutex::new(Vec::new()),
            verification_error: Mutex::new(None),
            members: Mutex::new(Vec::new()),
            members_cut: std::sync::atomic::AtomicBool::new(false),
            backup: Mutex::new(whinchat_protocol::KeyBackupState::Disabled),
            spaces: Mutex::new(Vec::new()),
            space_rooms: Mutex::new(Vec::new()),
            sso_options: Mutex::new(whinchat_protocol::SsoOptions::default()),
            sso_redirect: Mutex::new(None),
            call_seq: Mutex::new(0),
            signals_out: Mutex::new(Vec::new()),
            signals_peers: Mutex::new(Vec::new()),
            refuse_reoffer: std::sync::atomic::AtomicBool::new(false),
            ice: Mutex::new(vec![whinchat_protocol::IceServer {
                urls: vec!["stun:stun.example.invalid:3478".into()],
                username: None,
                credential: None,
            }]),
            call_error: Mutex::new(None),
            caps: Mutex::new(all_caps()),
            caps_snapshot: Mutex::new(None),
            security: Mutex::new(HashMap::from([(None, info(true, false, false))])),
            policy: Mutex::new(SecurityPolicy::default()),
            policies: Mutex::new(Vec::new()),
            privacy: Mutex::new(Vec::new()),
            unprotected: Mutex::new(false),
            action_error: Mutex::new(None),
            people: Mutex::new(Vec::new()),
            people_gate: Mutex::new(None),
            start_gate: Mutex::new(None),
            accept_gate: Mutex::new(None),
            hangup_gate: Mutex::new(None),
            files: Mutex::new(HashMap::new()),
            chunk_wait: Mutex::new(Duration::ZERO),
            uploads: Mutex::new(Vec::new()),
            voices: Mutex::new(Vec::new()),
            cal: Arc::new(super::calendar::fake::Fake::new()),
            pinned: Mutex::new(Vec::new()),
        })
    }

    fn log(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn emit(&self, event: Event) {
        let tx = self.events_tx.lock().unwrap();
        tx.as_ref()
            .expect("events() was called")
            .send(event)
            .unwrap();
    }

    fn has_events(&self) -> bool {
        self.events_tx.lock().unwrap().is_some()
    }

    fn gate_complete(&self) -> oneshot::Sender<std::result::Result<Account, ErrorKind>> {
        let (tx, rx) = oneshot::channel();
        *self.complete_gate.lock().unwrap() = Some(rx);
        tx
    }

    /// Makes the first call of `which` wait; the sender opens it.
    fn hold(which: &Gate<()>) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *which.lock().unwrap() = Some(rx);
        tx
    }

    async fn wait_at(&self, which: &Gate<()>) {
        let gate = which.lock().unwrap().take();
        if let Some(g) = gate {
            let _ = g.await;
        }
    }

    fn verification_result(&self) -> Result<()> {
        match *self.verification_error.lock().unwrap() {
            Some(k) => Err(Error::new(k, "x")),
            None => Ok(()),
        }
    }

    fn check_policy(&self) -> Result<()> {
        let refused =
            *self.unprotected.lock().unwrap() && !self.policy.lock().unwrap().allow_unprotected;
        if refused {
            Err(Error::new(ErrorKind::InsecureConnection, "no TLS"))
        } else {
            Ok(())
        }
    }
}

impl Backend for Fake {
    fn id(&self) -> &'static str {
        "corp"
    }
    fn capabilities(&self) -> Capabilities {
        (*self.caps_snapshot.lock().unwrap()).unwrap_or_else(|| *self.caps.lock().unwrap())
    }
    fn refresh_capabilities(&self) -> BoxFuture<'_, Result<()>> {
        if let Some(s) = self.caps_snapshot.lock().unwrap().as_mut() {
            *s = *self.caps.lock().unwrap();
        }
        Box::pin(async { Ok(()) })
    }
    fn data_sheet(&self) -> DataSheet {
        sheet()
    }
    fn list_calendars<'a>(
        &'a self,
        _: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::Calendar>>> {
        super::calendar::access::CalendarAccess::list_calendars(&*self.cal)
    }
    fn list_events<'a>(
        &'a self,
        _: &'a AccountId,
        range: whinchat_protocol::TimeRange,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::CalendarEvent>>> {
        super::calendar::access::CalendarAccess::list_events(&*self.cal, range)
    }
    fn create_event<'a>(
        &'a self,
        _: &'a AccountId,
        event: &'a whinchat_protocol::CalendarEvent,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CalendarEvent>> {
        super::calendar::access::CalendarAccess::create_event(&*self.cal, event)
    }
    fn update_event<'a>(
        &'a self,
        _: &'a AccountId,
        event: &'a whinchat_protocol::CalendarEvent,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CalendarEvent>> {
        super::calendar::access::CalendarAccess::update_event(&*self.cal, event)
    }
    fn delete_event<'a>(
        &'a self,
        _: &'a AccountId,
        calendar: &'a whinchat_protocol::CalendarId,
        event: &'a whinchat_protocol::CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        super::calendar::access::CalendarAccess::delete_event(&*self.cal, calendar, event, etag)
    }
    fn security<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async move {
            self.log(format!(
                "security {}",
                conversation.map_or("-", |c| c.0.as_str())
            ));
            self.check_policy()?;
            let map = self.security.lock().unwrap();
            map.get(&conversation.map(|c| c.0.clone()))
                .cloned()
                .ok_or_else(|| Error::new(ErrorKind::Unsupported, "x"))
        })
    }
    fn set_security_policy<'a>(
        &'a self,
        _: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log("set_security_policy");
            self.wait_at(&self.policy_gate).await;
            *self.policy.lock().unwrap() = *policy;
            self.policies.lock().unwrap().push(*policy);
            Ok(())
        })
    }
    fn set_privacy<'a>(
        &'a self,
        _: &'a AccountId,
        s: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log("set_privacy");
            if let Some(k) = *self.privacy_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            self.privacy.lock().unwrap().push(s.clone());
            Ok(())
        })
    }
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(async move {
            self.log("accounts");
            self.wait_at(&self.accounts_gate).await;
            self.accounts
                .lock()
                .unwrap()
                .clone()
                .map_err(|k| Error::new(k, "x"))
        })
    }
    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        Box::pin(async move {
            self.log(format!("begin {method:?} {kind:?}"));
            if let Some(k) = *self.begin_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            Ok(self.prompt.lock().unwrap().clone())
        })
    }
    fn complete_sign_in<'a>(
        &'a self,
        _: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async move {
            self.log(format!("complete {response:?}"));
            let rx = self.complete_gate.lock().unwrap().take().expect("scripted");
            match rx.await {
                Ok(Ok(account)) => {
                    *self.accounts.lock().unwrap() = Ok(vec![account.clone()]);
                    Ok(account)
                }
                Ok(Err(k)) => Err(Error::new(k, "x")),
                Err(_) => Err(Error::new(ErrorKind::Service, "gone")),
            }
        })
    }
    fn sign_in_with_password<'a>(
        &'a self,
        user: &'a str,
        password: &'a str,
        _kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async move {
            // (The call log never holds the password.)
            self.log(format!("password sign-in {user}"));
            self.passwords
                .lock()
                .unwrap()
                .push((user.into(), password.into()));
            let rx = self.complete_gate.lock().unwrap().take().expect("scripted");
            match rx.await {
                Ok(Ok(account)) => {
                    *self.accounts.lock().unwrap() = Ok(vec![account.clone()]);
                    Ok(account)
                }
                Ok(Err(k)) => Err(Error::new(k, "x")),
                Err(_) => Err(Error::new(ErrorKind::Service, "gone")),
            }
        })
    }
    fn continue_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        input: &'a str,
    ) -> BoxFuture<'a, Result<SignInOutcome>> {
        Box::pin(async move {
            let step = prompt.user_code.clone().unwrap_or_default();
            // (The call log never holds the input.)
            self.log(format!("continue {step}"));
            self.inputs.lock().unwrap().push((step, input.into()));
            match self.steps.lock().unwrap().pop_front() {
                Some(Ok(SignInOutcome::Done(account))) => {
                    *self.accounts.lock().unwrap() = Ok(vec![account.clone()]);
                    Ok(SignInOutcome::Done(account))
                }
                Some(Ok(next)) => Ok(next),
                Some(Err(k)) => Err(Error::new(k, "x")),
                None => Err(Error::new(ErrorKind::Unsupported, "no script")),
            }
        })
    }
    fn start_verification<'a>(
        &'a self,
        account: &'a AccountId,
        with: &'a AccountId,
    ) -> BoxFuture<'a, Result<VerificationId>> {
        Box::pin(async move {
            self.log(format!("start_verification {account} {with}"));
            self.verification_result()?;
            Ok(VerificationId("v1".into()))
        })
    }
    fn accept_verification<'a>(
        &'a self,
        _: &'a AccountId,
        v: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("accept_verification {}", v.0));
            self.verification_result()
        })
    }
    fn confirm_verification<'a>(
        &'a self,
        _: &'a AccountId,
        v: &'a VerificationId,
        matches: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("confirm_verification {} {matches}", v.0));
            self.verification_result()
        })
    }
    fn cancel_verification<'a>(
        &'a self,
        _: &'a AccountId,
        v: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("cancel_verification {}", v.0));
            self.verification_result()
        })
    }
    fn list_members<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::Member>>> {
        Box::pin(async move {
            self.log(format!("list_members {conversation}"));
            self.verification_result()?;
            Ok(self.members.lock().unwrap().clone())
        })
    }
    fn list_members_cut<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<(Vec<whinchat_protocol::Member>, bool)>> {
        Box::pin(async move {
            let members = self.list_members(account, conversation).await?;
            Ok((members, self.members_cut.load(Ordering::Relaxed)))
        })
    }
    fn sso_options(&self) -> BoxFuture<'_, Result<whinchat_protocol::SsoOptions>> {
        Box::pin(async move {
            self.log("sso_options");
            Ok(self.sso_options.lock().unwrap().clone())
        })
    }
    fn begin_sso_sign_in<'a>(
        &'a self,
        provider: Option<&'a str>,
        redirect: &'a str,
    ) -> BoxFuture<'a, Result<SignInPrompt>> {
        Box::pin(async move {
            self.log(format!("begin_sso {}", provider.unwrap_or("-")));
            if let Some(k) = *self.begin_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            *self.sso_redirect.lock().unwrap() = Some(redirect.to_string());
            Ok(SignInPrompt {
                id: 9,
                method: SignInMethod::Browser,
                url: "https://hs.example.invalid/sso".into(),
                user_code: None,
                expires_in_secs: None,
                needs_response: true,
                hint: String::new(),
            })
        })
    }
    fn list_spaces<'a>(
        &'a self,
        _: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::Space>>> {
        Box::pin(async move {
            self.log("list_spaces");
            Ok(self.spaces.lock().unwrap().clone())
        })
    }
    fn space_hierarchy<'a>(
        &'a self,
        _: &'a AccountId,
        space: &'a ConversationId,
        _: usize,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::SpaceRoom>>> {
        Box::pin(async move {
            self.log(format!("space_hierarchy {space}"));
            self.verification_result()?;
            Ok(self.space_rooms.lock().unwrap().clone())
        })
    }
    fn join_space_room<'a>(
        &'a self,
        _: &'a AccountId,
        room: &'a ConversationId,
        via: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("join_space_room {room} {}", via.join(",")));
            self.verification_result()
        })
    }
    fn key_backup_state<'a>(
        &'a self,
        _: &'a AccountId,
    ) -> BoxFuture<'a, Result<whinchat_protocol::KeyBackupState>> {
        Box::pin(async move {
            self.log("key_backup_state");
            self.verification_result()?;
            Ok(*self.backup.lock().unwrap())
        })
    }
    fn enable_key_backup<'a>(
        &'a self,
        _: &'a AccountId,
    ) -> BoxFuture<'a, Result<whinchat_protocol::RecoveryKey>> {
        Box::pin(async move {
            self.log("enable_key_backup");
            self.verification_result()?;
            *self.backup.lock().unwrap() = whinchat_protocol::KeyBackupState::Enabled;
            Ok(whinchat_protocol::RecoveryKey::new(
                "EsTc DEMO 0000 1111".into(),
            ))
        })
    }
    fn restore_key_backup<'a>(
        &'a self,
        _: &'a AccountId,
        key: &'a whinchat_protocol::RecoveryKey,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            // The call log never holds the key, only whether it fits.
            let fits = key.expose() == "EsTc DEMO 0000 1111";
            self.log(format!("restore_key_backup {fits}"));
            self.verification_result()?;
            if !fits {
                return Err(Error::new(ErrorKind::PermissionDenied, "x"));
            }
            *self.backup.lock().unwrap() = whinchat_protocol::KeyBackupState::Enabled;
            Ok(())
        })
    }
    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("sign_out {account}"));
            if let Some(k) = *self.sign_out_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            *self.accounts.lock().unwrap() = Err(ErrorKind::NotSignedIn);
            Ok(())
        })
    }
    fn conversations<'a>(
        &'a self,
        _: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            self.log(format!("conversations {limit}"));
            self.check_policy()?;
            if let Some(k) = *self.convs_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            Ok(self.convs.lock().unwrap().clone())
        })
    }
    fn conversations_page<'a>(
        &'a self,
        _: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        Box::pin(async move {
            self.log(format!("page {} {limit}", cursor.unwrap_or("-")));
            if let Some(k) = *self.convs_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            whinchat_protocol::page_of(self.convs.lock().unwrap().clone(), cursor, limit)
        })
    }
    fn search_conversations<'a>(
        &'a self,
        _: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            self.log(format!("search_conversations {query}"));
            if let Some(k) = *self.search_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            let all = self.convs.lock().unwrap().clone();
            Ok(whinchat_protocol::search_titles(all, query, limit))
        })
    }
    fn messages<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            self.log(format!("messages {conversation} {limit}"));
            self.wait_at(&self.messages_gate).await;
            if let Some(k) = *self.messages_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            Ok(self
                .history
                .lock()
                .unwrap()
                .get(&conversation.0)
                .cloned()
                .unwrap_or_default())
        })
    }
    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("send {account} {conversation} {text}"));
            let gate = self.send_gate.lock().unwrap().take();
            if let Some(g) = gate {
                let _ = g.await;
            }
            match *self.send_result.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn send_message_with<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        m: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let ranges: Vec<String> = m
                .mentions
                .iter()
                .map(|x| format!("{}+{}={}", x.start, x.len, x.account_or_user_id))
                .collect();
            self.log(format!(
                "send_with {conversation} reply={} mentions={} {}",
                m.reply_to.as_ref().map_or("-", |r| r.0.as_str()),
                ranges.join(","),
                m.text
            ));
            if let Some(doc) = &m.format {
                self.log(format!("format {conversation} {}", doc.to_source()));
            }
            let gate = self.send_with_gate.lock().unwrap().take();
            if let Some(g) = gate {
                let _ = g.await;
            }
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if let Some(doc) = &edit.format {
                self.log(format!(
                    "format {conversation} {message} {}",
                    doc.to_source()
                ));
            }
            self.edit_message(account, conversation, message, &edit.text, &edit.mentions)
                .await
        })
    }
    fn edit_message<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!(
                "edit {conversation} {message} {text} {}",
                mentions.len()
            ));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn delete_message<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("delete {conversation} {message}"));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn react<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("react {conversation} {message} {emoji} {action:?}"));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn pin_message<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("pin {conversation} {message}"));
            if let Some(k) = *self.action_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            let found = self.history.lock().unwrap()[&conversation.0]
                .iter()
                .find(|m| m.id == *message)
                .cloned();
            self.pinned.lock().unwrap().extend(found);
            Ok(())
        })
    }
    fn unpin_message<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("unpin {conversation} {message}"));
            self.pinned.lock().unwrap().retain(|m| m.id != *message);
            Ok(())
        })
    }
    fn list_pinned<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            self.log(format!("pinned {conversation}"));
            Ok(self.pinned.lock().unwrap().clone())
        })
    }
    fn create_poll<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a whinchat_protocol::NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!(
                "poll {conversation} {} {} {}",
                poll.question,
                poll.options.join("/"),
                poll.multiple
            ));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn vote_poll<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!(
                "vote {conversation} {message} {}",
                options.join(",")
            ));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn close_poll<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("close {conversation} {message}"));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn send_in_thread<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        root: &'a MessageId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("thread {conversation} {root} {}", message.text));
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn search_people<'a>(
        &'a self,
        _: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        Box::pin(async move {
            self.log(format!("people {query}"));
            let gate = self.people_gate.lock().unwrap().take();
            if let Some(g) = gate {
                let _ = g.await;
            }
            let q = query.to_lowercase();
            Ok(self
                .people
                .lock()
                .unwrap()
                .iter()
                .filter(|p| p.display_name.to_lowercase().contains(&q))
                .take(limit)
                .cloned()
                .collect())
        })
    }
    fn send_attachment<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a whinchat_protocol::AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let inline = matches!(
                upload.bytes_source,
                whinchat_protocol::AttachmentSource::Inline(_)
            );
            self.log(format!("upload {conversation} {}", upload.name));
            // A path is read while the call runs, as a real backend does.
            if let whinchat_protocol::AttachmentSource::Path(p) = &upload.bytes_source
                && std::fs::metadata(p).ok().map(|m| m.len()) != Some(upload.size)
            {
                return Err(Error::new(ErrorKind::NotFound, "x"));
            }
            self.uploads
                .lock()
                .unwrap()
                .push((upload.name.clone(), upload.size, inline));
            if let Some(v) = &upload.voice {
                self.voices
                    .lock()
                    .unwrap()
                    .push((upload.mime.clone(), v.clone()));
            }
            match *self.action_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn fetch_attachment<'a>(
        &'a self,
        _: &'a AccountId,
        _: &'a ConversationId,
        attachment: &'a whinchat_protocol::AttachmentId,
        _max: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<whinchat_protocol::AttachmentChunk>>>> {
        Box::pin(async move {
            self.log(format!("fetch {attachment}"));
            let bytes = self
                .files
                .lock()
                .unwrap()
                .get(&attachment.0)
                .cloned()
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "x"))?;
            let wait = *self.chunk_wait.lock().unwrap();
            let chunks: Vec<_> = bytes
                .chunks(whinchat_protocol::attachment::CHUNK_BYTES)
                .scan(0u64, |at, c| {
                    let r = whinchat_protocol::AttachmentChunk {
                        offset: *at,
                        data: c.to_vec(),
                    };
                    *at += c.len() as u64;
                    Some(r)
                })
                .collect();
            let stream = futures::stream::iter(chunks).then(move |c| async move {
                tokio::time::sleep(wait).await;
                Ok(c)
            });
            Ok(Box::pin(stream) as BoxStream<'static, _>)
        })
    }
    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a whinchat_protocol::AttachmentId,
        max: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<whinchat_protocol::AttachmentChunk>>>> {
        Box::pin(async move {
            self.log(format!("thumbnail {attachment}"));
            self.fetch_attachment(account, conversation, attachment, max)
                .await
        })
    }
    fn mark_read<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("mark_read {conversation}"));
            Ok(())
        })
    }
    fn mark_unread<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("mark_unread {conversation} {unread}"));
            Ok(())
        })
    }
    fn set_muted<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        mute: whinchat_protocol::MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("set_muted {conversation} {mute:?}"));
            match *self.muted_error.lock().unwrap() {
                Some(kind) => Err(Error::new(kind, "x")),
                None => Ok(()),
            }
        })
    }
    fn presence<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            self.log("presence");
            Ok(*self.presence.lock().unwrap())
        })
    }
    fn set_presence<'a>(
        &'a self,
        _: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("set_presence {presence:?}"));
            if let Some(k) = *self.presence_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            *self.presence.lock().unwrap() = presence.unwrap_or(Presence::Available);
            Ok(())
        })
    }
    fn start_call<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        kind: whinchat_protocol::CallKind,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CallInfo>> {
        Box::pin(async move {
            self.log(format!("start_call {conversation} {kind:?}"));
            self.wait_at(&self.start_gate).await;
            if let Some(k) = *self.call_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            let n = {
                let mut seq = self.call_seq.lock().unwrap();
                *seq += 1;
                *seq
            };
            Ok(whinchat_protocol::CallInfo {
                id: whinchat_protocol::CallId(format!("out-{n}")),
                conversation: conversation.clone(),
                direction: whinchat_protocol::CallDirection::Outgoing,
                kind,
                peer: "Peer".into(),
                group: false,
                security: whinchat_protocol::CallSecurity::None,
            })
        })
    }
    fn accept_call<'a>(
        &'a self,
        _: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
        kind: whinchat_protocol::CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("accept_call {call} {kind:?}"));
            self.wait_at(&self.accept_gate).await;
            match *self.call_error.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn decline_call<'a>(
        &'a self,
        _: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("decline_call {call}"));
            Ok(())
        })
    }
    fn hangup<'a>(
        &'a self,
        _: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("hangup {call}"));
            self.wait_at(&self.hangup_gate).await;
            Ok(())
        })
    }
    fn send_call_signal<'a>(
        &'a self,
        _: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
        peer: &'a str,
        signal: &'a whinchat_protocol::CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("send_call_signal {call} peer={peer:?}"));
            if self.refuse_reoffer.load(Ordering::SeqCst)
                && matches!(signal, whinchat_protocol::CallSignal::Offer(_))
                && self
                    .signals_out
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|s| matches!(s, whinchat_protocol::CallSignal::Offer(_)))
            {
                return Err(Error::new(ErrorKind::InvalidInput, "no second offer"));
            }
            self.signals_out.lock().unwrap().push(signal.clone());
            self.signals_peers
                .lock()
                .unwrap()
                .push((peer.to_string(), signal.clone()));
            Ok(())
        })
    }
    fn call_ice_servers<'a>(
        &'a self,
        _: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::IceServer>>> {
        Box::pin(async move {
            self.log("call_ice_servers");
            Ok(self.ice.lock().unwrap().clone())
        })
    }
    fn events<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            self.log("events");
            self.wait_at(&self.events_gate).await;
            self.check_policy()?;
            let (tx, rx) = mpsc::unbounded_channel();
            *self.events_tx.lock().unwrap() = Some(tx);
            let stream =
                futures::stream::unfold(
                    rx,
                    |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
                );
            Ok(Box::pin(stream) as BoxStream<'static, Event>)
        })
    }
}

/// Makes `Fake`s, one per profile, and remembers them.
struct FakeFactory {
    /// Profiles with a stored sign-in (they come up signed in).
    signed_in: Mutex<HashSet<String>>,
    listed: Vec<String>,
    made: Mutex<Vec<Arc<Fake>>>,
    options: Mutex<Vec<(String, BTreeMap<String, String>)>>,
    /// The profiles `remove_profile` was asked for, in order.
    removed: Mutex<Vec<String>>,
    /// Opened by a test to finish the sign-in of an instance that was not signed in.
    gates: Mutex<Vec<oneshot::Sender<std::result::Result<Account, ErrorKind>>>>,
    /// Applied to every new instance before it is used.
    setup: Mutex<Option<Setup>>,
    /// The backend id the factory answers to (`corp` unless a test needs another).
    id: &'static str,
}

impl FakeFactory {
    fn new(listed: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            signed_in: Mutex::new(listed.iter().map(ToString::to_string).collect()),
            listed: listed.iter().map(ToString::to_string).collect(),
            made: Mutex::new(Vec::new()),
            options: Mutex::new(Vec::new()),
            removed: Mutex::new(Vec::new()),
            gates: Mutex::new(Vec::new()),
            setup: Mutex::new(None),
            id: "corp",
        })
    }

    /// A factory that answers to `id`, for a backend the interface treats
    /// differently (for example `matrix`, which signs in with a password).
    fn with_id(listed: &[&str], id: &'static str) -> Arc<Self> {
        let mut f = Arc::try_unwrap(Self::new(listed)).unwrap_or_else(|_| unreachable!());
        f.id = id;
        Arc::new(f)
    }

    fn fake(&self, profile: &str) -> Arc<Fake> {
        self.made
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|f| f.profile == profile)
            .unwrap_or_else(|| panic!("no instance for {profile}"))
            .clone()
    }

    fn made(&self) -> Vec<String> {
        self.made
            .lock()
            .unwrap()
            .iter()
            .map(|f| f.profile.clone())
            .collect()
    }

    /// Finishes the sign-in of the instance made last.
    fn finish_sign_in(&self, result: std::result::Result<Account, ErrorKind>) {
        let gate = self
            .gates
            .lock()
            .unwrap()
            .pop()
            .expect("a sign-in is waiting");
        gate.send(result).unwrap();
    }

    /// The instance made last, for a sign-in under a generated profile.
    fn newest(&self) -> Arc<Fake> {
        self.made
            .lock()
            .unwrap()
            .last()
            .expect("an instance")
            .clone()
    }
}

impl BackendFactory for FakeFactory {
    fn id(&self) -> &'static str {
        self.id
    }
    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        let signed_in = self.signed_in.lock().unwrap().contains(profile);
        let fake = Fake::new(profile, signed_in);
        if let Some(f) = self.setup.lock().unwrap().as_ref() {
            f(&fake);
        }
        if !signed_in {
            let gate = fake.gate_complete();
            self.gates.lock().unwrap().push(gate);
        }
        self.made.lock().unwrap().push(fake.clone());
        Ok(fake)
    }
    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        self.options
            .lock()
            .unwrap()
            .push((profile.into(), options.clone()));
        self.create(profile)
    }
    fn remove_profile(&self, profile: &str) -> Result<()> {
        self.removed.lock().unwrap().push(profile.into());
        Ok(())
    }
    fn profiles(&self) -> Vec<String> {
        self.listed.clone()
    }
}

// ---- the hub ----

struct Harness {
    core: Arc<Core>,
    factory: Arc<FakeFactory>,
    dir: TempDir,
    changes: Arc<AtomicUsize>,
}

fn send_cmd(account: &str, conversation: &str, text: &str) -> Command {
    Command::Send {
        account: account.into(),
        conversation: conversation.into(),
        text: text.into(),
    }
}

fn start(name: &str, factory: &Arc<FakeFactory>) -> Harness {
    start_with(name, factory, |_, _| {})
}

fn start_with(
    name: &str,
    factory: &Arc<FakeFactory>,
    prepare: impl FnOnce(&mut CoreConfig, &std::path::Path),
) -> Harness {
    start_in(temp_dir(name), factory, prepare)
}

/// Starts on the files of an earlier run.
fn start_in(
    dir: TempDir,
    factory: &Arc<FakeFactory>,
    prepare: impl FnOnce(&mut CoreConfig, &std::path::Path),
) -> Harness {
    let mut config = CoreConfig {
        factories: vec![factory.clone() as Arc<dyn BackendFactory>],
        paths: LocalPaths::beside(dir.join("gui.json"), Vec::new()),
        language_override: Some("en".into()),
        ..CoreConfig::default()
    };
    prepare(&mut config, &dir);
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = changes.clone();
    let core = Core::start(
        &tokio::runtime::Handle::current(),
        config,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    Harness {
        core,
        factory: factory.clone(),
        dir,
        changes,
    }
}

/// How long a test waits for something that runs on its own; the deadline is
/// time, not a count of polls, so a starved machine cannot shorten it.
const WAIT: Duration = Duration::from_secs(5);

async fn until_ok(what: &str, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + WAIT;
    while !done() {
        assert!(
            std::time::Instant::now() < end,
            "timeout waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

impl Harness {
    async fn until(&self, what: &str, done: impl Fn(&Snapshot) -> bool) -> Snapshot {
        until_ok(what, || done(&self.core.snapshot())).await;
        self.core.snapshot()
    }

    /// The accounts are up: loaded, connected through their event streams.
    async fn ready(&self, profiles: &[&str]) {
        for p in profiles {
            until_ok("instance", || self.factory.made().iter().any(|m| m == p)).await;
            let f = self.factory.fake(p);
            until_ok("events", || f.has_events()).await;
            f.emit(Event::Connection(ConnectionState::Connected));
        }
        until_ok("connected", || {
            let rows: Vec<_> = self
                .core
                .accounts_rows()
                .into_iter()
                .filter(|r| profiles.iter().any(|p| r.account_id == format!("corp:{p}")))
                .collect();
            rows.len() == profiles.len()
                && rows
                    .iter()
                    .all(|r| r.state == "connected" && r.presence != "unknown")
        })
        .await;
    }

    fn send(&self, c: Command) {
        self.core.dispatch(c);
    }

    fn account_ids(&self) -> Vec<String> {
        self.core
            .accounts_rows()
            .into_iter()
            .map(|r| r.account_id)
            .collect()
    }

    fn select(&self, account: &str, conv: &str) {
        self.send(Command::Select {
            account: account.into(),
            conversation: conv.into(),
        });
    }

    async fn idle(&self) {
        until_ok("idle", || !self.core.snapshot().busy).await;
    }
}

/// The file's JSON, `Null` while it is missing (a test polls for the first write).
fn read_json(path: &std::path::Path) -> serde_json::Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

#[tokio::test]
async fn start_restores_the_listed_profiles_and_loads_everything_in_order() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("restore", &factory);
    h.ready(&["p1", "p2"]).await;
    let s = h.core.snapshot();
    assert!(s.signed_in && s.sign_in_state == "idle" && s.error_text.is_empty());
    assert_eq!(h.account_ids(), ["corp:p1", "corp:p2"]);
    assert_eq!(s.presence, "busy");
    let rows = h.core.conversation_rows();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].title, "Demo Charlie");
    // Order per instance: accounts, policy, privacy, security, conversations, events, presence.
    let calls = factory.fake("p1").calls();
    assert_eq!(
        calls[..7],
        [
            "accounts",
            "set_security_policy",
            "set_privacy",
            "security -",
            "conversations 50",
            "events",
            "presence"
        ]
    );
    assert!(h.changes.load(Ordering::SeqCst) > 0);
    h.idle().await;
    // The accounts were written to the store, with suggested label, colour and abbreviation.
    // Each account's write may come after the file exists with the other one.
    until_ok("store", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"]
            .as_array()
            .is_some_and(|a| a.len() == 2)
    })
    .await;
    let accounts = read_json(&h.dir.join("gui-accounts.json"))["accounts"].clone();
    assert_eq!(accounts[0]["profile"], "p1");
    assert!(accounts[0]["color"].as_str().unwrap().starts_with('#'));
}

#[tokio::test]
async fn stored_profiles_come_up_too_and_unknown_backends_are_ignored() {
    let factory = FakeFactory::new(&[]);
    factory.signed_in.lock().unwrap().insert("old".into());
    let h = start_with("stored", &factory, |c, _| {
        let mut a = AccountMeta::new("corp", "old");
        a.label = "Stored".into();
        a.color = "#112233".into();
        a.abbr = "ST".into();
        let ghost = AccountMeta::new("gone", "x");
        c.initial_store = Some(StoreData {
            areas: vec![],
            accounts: vec![a, ghost],
        });
    });
    h.ready(&["old"]).await;
    let row = h.core.accounts_rows().remove(0);
    assert_eq!(
        (row.label.as_str(), row.color.as_str(), row.abbr.as_str()),
        ("Stored", "#112233", "ST")
    );
    assert_eq!(factory.made(), ["old"], "no factory for `gone`");
}

#[tokio::test]
async fn not_signed_in_is_no_account_and_no_error() {
    let factory = FakeFactory::new(&["p1"]);
    factory.signed_in.lock().unwrap().clear();
    let h = start("nosignin", &factory);
    until_ok("asked", || {
        !factory.made().is_empty() && !factory.fake("p1").calls().is_empty()
    })
    .await;
    h.idle().await;
    let s = h.core.snapshot();
    assert!(!s.signed_in);
    assert_eq!(s.error_text, "");
    assert_eq!(s.connection, "offline");
    assert_eq!(factory.fake("p1").calls(), ["accounts"]);
}

#[tokio::test]
async fn other_start_errors_show_a_translated_text() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.accounts.lock().unwrap() = Err(ErrorKind::Network);
    }));
    let h = start("starterror", &factory);
    let s = h.until("error", |s| !s.error_text.is_empty()).await;
    assert_eq!(
        s.error_text,
        "The service could not be reached. Check your connection."
    );
    assert!(!s.signed_in);
    h.send(Command::ClearError);
    h.until("cleared", |s| s.error_text.is_empty()).await;
}

#[tokio::test]
async fn no_backend_is_offline_and_idle() {
    let h = start_with("nobackend", &FakeFactory::new(&[]), |c, _| {
        c.factories.clear();
    });
    let s = h.core.snapshot();
    assert!(!s.signed_in && s.connection == "offline" && !s.busy);
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert_eq!(s.error_text, "This is not supported.");
}

#[tokio::test]
async fn two_accounts_of_one_backend_stay_apart() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("isolation", &factory);
    h.ready(&["p1", "p2"]).await;
    let (f1, f2) = (factory.fake("p1"), factory.fake("p2"));
    // The same raw conversation id in both: the keys differ.
    let rows = h.core.conversation_rows();
    let mut keys: Vec<_> = rows.iter().map(|r| r.key.clone()).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 4);
    // An event of one account changes only that account.
    f2.emit(Event::Message(msg("c2", "n1", "hello", false, 99_999)));
    until_ok("unread", || h.core.accounts_rows()[1].unread == 1).await;
    assert_eq!(h.core.accounts_rows()[0].unread, 0);
    // Selecting loads from, and sending goes to, the right instance.
    h.select("corp:p2", "c1");
    h.until("selected", |s| s.current_account_id == "corp:p2")
        .await;
    until_ok("history", || h.core.message_rows().len() == 2).await;
    assert!(f2.calls().contains(&"messages c1 50".to_string()));
    assert!(!f1.calls().iter().any(|c| c.starts_with("messages")));
    h.send(send_cmd("corp:p2", "c1", "hi"));
    until_ok("sent", || {
        f2.calls().iter().any(|c| c == "send p2-acct c1 hi")
    })
    .await;
    assert!(!f1.calls().iter().any(|c| c.starts_with("send")));
    assert_eq!(
        h.core.snapshot().current_account_name,
        h.core.accounts_rows()[1].label
    );
    // One account losing its connection leaves the other connected.
    f1.emit(Event::Connection(ConnectionState::Reconnecting));
    until_ok("reconnecting", || {
        h.core.accounts_rows()[0].state == "reconnecting"
    })
    .await;
    assert_eq!(h.core.accounts_rows()[1].state, "connected");
    assert_eq!(h.core.snapshot().connection, "connected");
}

#[tokio::test]
async fn selecting_loads_the_history_marks_it_read_and_fetches_the_conversations_security() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("select", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.security
        .lock()
        .unwrap()
        .insert(Some("c1".into()), info(true, true, true));
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    until_ok("read", || f.calls().contains(&"mark_read c1".to_string())).await;
    until_ok("security", || h.core.snapshot().current_level == "quantum").await;
    assert_eq!(h.core.snapshot().current_title, "Demo Bravo");
    let row = h
        .core
        .conversation_rows()
        .into_iter()
        .find(|c| c.conv_id == "c1")
        .unwrap();
    assert_eq!(row.level, "quantum");
    // The other conversation shows the account's level.
    let other = h
        .core
        .conversation_rows()
        .into_iter()
        .find(|c| c.conv_id == "c2")
        .unwrap();
    assert_eq!(other.level, "encrypted");
    // After a reconnect the protection is asked again.
    f.security
        .lock()
        .unwrap()
        .insert(Some("c1".into()), info(true, false, true));
    f.emit(Event::Connection(ConnectionState::Connected));
    until_ok("refetched", || h.core.snapshot().current_level == "e2e").await;
}

#[tokio::test]
async fn what_the_backend_does_not_report_stays_unknown() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| f.security.lock().unwrap().clear()));
    let h = start("unknownsec", &factory);
    h.ready(&["p1"]).await;
    assert_eq!(h.core.accounts_rows()[0].level, "unknown");
    h.select("corp:p1", "c1");
    h.until("sel", |s| s.current_key.ends_with("|c1")).await;
    until_ok("asked", || {
        factory
            .fake("p1")
            .calls()
            .contains(&"security c1".to_string())
    })
    .await;
    assert_eq!(h.core.snapshot().current_level, "unknown");
    let d: serde_json::Value =
        serde_json::from_str(&h.core.security_details("corp:p1", "c1")).unwrap();
    assert_eq!(d["known"], false);
}

#[tokio::test]
async fn an_unprotected_connection_is_blocked_until_the_person_allows_it() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        if f.profile == "p1" {
            *f.unprotected.lock().unwrap() = true;
            f.security
                .lock()
                .unwrap()
                .insert(None, info(false, false, false));
        }
    }));
    let h = start("blocked", &factory);
    until_ok("blocked", || {
        h.core
            .accounts_rows()
            .first()
            .is_some_and(|r| r.state == "blocked")
    })
    .await;
    let row = h.core.accounts_rows().remove(0);
    assert_eq!(row.level, "unprotected");
    assert!(row.error_text.contains("blocked"), "{}", row.error_text);
    assert!(!row.allow_unprotected);
    assert_eq!(h.core.snapshot().error_text, "");
    // The other account is not affected. The refused one never got an event stream.
    h.ready(&["p2"]).await;
    assert!(!factory.fake("p1").has_events());
    assert!(
        h.core
            .conversation_rows()
            .iter()
            .all(|c| c.account_id == "corp:p2")
    );

    h.send(Command::SetAllowUnprotected("corp:p1".into(), true));
    let f1 = factory.fake("p1");
    until_ok("events", || f1.has_events()).await;
    f1.emit(Event::Connection(ConnectionState::Connected));
    until_ok("unblocked", || {
        h.core.accounts_rows()[0].state == "connected"
    })
    .await;
    let row = h.core.accounts_rows().remove(0);
    assert!(row.allow_unprotected && row.error_text.is_empty());
    assert_eq!(row.level, "unprotected", "allowed, but the level stays");
    assert!(
        f1.policies
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .allow_unprotected
    );
    until_ok("store", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"][0]["allowUnprotected"] == true
    })
    .await;
}

#[tokio::test]
async fn the_policy_reaches_the_backend_when_the_instance_starts_and_whenever_it_changes() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("policy", &factory);
    h.ready(&["p1", "p2"]).await;
    for p in ["p1", "p2"] {
        assert_eq!(
            factory.fake(p).policies.lock().unwrap()[0],
            SecurityPolicy::default()
        );
    }
    h.send(Command::SetRequireQuantumSafe(true));
    h.until("switch", |s| s.require_quantum_safe).await;
    for p in ["p1", "p2"] {
        let f = factory.fake(p);
        until_ok("pushed", || {
            f.policies
                .lock()
                .unwrap()
                .last()
                .is_some_and(|x| x.require_quantum_safe)
        })
        .await;
    }
    // The switch is saved in the settings file and is read again at the next start.
    until_ok("saved", || {
        std::fs::read_to_string(h.dir.join("gui.json"))
            .is_ok_and(|t| t.contains("\"requireQuantumSafe\": true"))
    })
    .await;
    assert!(Settings::load(&h.dir.join("gui.json"), None).require_quantum_safe);
}

#[tokio::test]
async fn privacy_settings_are_pushed_per_account_and_saved() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("privacy", &factory);
    h.ready(&["p1", "p2"]).await;
    let f1 = factory.fake("p1");
    h.send(Command::SetReadReceipts("corp:p1".into(), false));
    until_ok("pushed", || {
        f1.privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| !p.read_receipts)
    })
    .await;
    h.send(Command::SetTypingIndicator("corp:p1".into(), false));
    until_ok("typing", || {
        f1.privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| !p.typing_indicator)
    })
    .await;
    h.send(Command::LoadDataSheet("corp:p1".into()));
    h.send(Command::SetFeatureEnabled {
        account: "corp:p1".into(),
        feature: feature::GIFS.into(),
        enabled: false,
    });
    until_ok("feature", || {
        f1.privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| p.disabled_features.contains(feature::GIFS))
    })
    .await;
    assert!(
        factory
            .fake("p2")
            .privacy
            .lock()
            .unwrap()
            .iter()
            .all(|p| p.read_receipts && p.disabled_features.is_empty())
    );
    let rows = h.core.sheet_rows();
    assert_eq!(
        rows.iter().map(|r| r.enabled).collect::<Vec<_>>(),
        [true, false, false, true, true, true]
    );
    until_ok("store", || {
        let a = &read_json(&h.dir.join("gui-accounts.json"))["accounts"][0];
        a["readReceipts"] == false
            && a["typingIndicator"] == false
            && a["disabledFeatures"] == serde_json::json!(["gifs"])
    })
    .await;
    // A non-optional feature does not toggle.
    h.send(Command::SetFeatureEnabled {
        account: "corp:p1".into(),
        feature: "messages".into(),
        enabled: false,
    });
    h.idle().await;
    assert!(h.core.sheet_rows()[0].enabled);
}

#[tokio::test]
async fn traffic_events_of_every_account_fill_the_log_and_the_file() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("traffic", &factory);
    h.ready(&["p1", "p2"]).await;
    let now = super::state::now_ms();
    factory
        .fake("p1")
        .emit(Event::Traffic(record(now - 10, "one.example.invalid")));
    factory
        .fake("p2")
        .emit(Event::Traffic(record(now, "two.example.invalid")));
    until_ok("rows", || h.core.traffic_rows().len() == 2).await;
    let rows = h.core.traffic_rows();
    assert_eq!(
        (rows[0].host.as_str(), rows[0].account_id.as_str()),
        ("two.example.invalid", "corp:p2")
    );
    let path = h.dir.join("traffic.jsonl");
    until_ok("file", || {
        std::fs::read_to_string(&path).is_ok_and(|t| t.lines().count() == 2)
    })
    .await;
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("hello"), "never content");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    h.send(Command::ClearTraffic);
    until_ok("cleared", || h.core.traffic_rows().is_empty()).await;
    until_ok("file cleared", || {
        std::fs::read_to_string(&path).is_ok_and(|t| t.is_empty())
    })
    .await;
}

#[tokio::test]
async fn the_traffic_log_of_the_last_24_hours_comes_back_after_a_restart() {
    let now = super::state::now_ms();
    let factory = FakeFactory::new(&[]);
    let h = start_with("traffic-restart", &factory, |_, dir| {
        let mut log = TrafficLog::default();
        let old = log.push(
            "corp:p1",
            &record(now - 25 * 3_600_000, "old.example.invalid"),
        );
        let new = log.push("corp:p1", &record(now - 1_000, "new.example.invalid"));
        super::traffic::append(&dir.join("traffic.jsonl"), &old).unwrap();
        super::traffic::append(&dir.join("traffic.jsonl"), &new).unwrap();
    });
    let rows = h.core.traffic_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].host, "new.example.invalid");
    // The file was cut as well.
    until_ok("pruned", || {
        std::fs::read_to_string(h.dir.join("traffic.jsonl")).is_ok_and(|t| t.lines().count() == 1)
    })
    .await;
}

#[tokio::test]
async fn presence_is_set_per_account_or_for_all() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("presence", &factory);
    h.ready(&["p1", "p2"]).await;
    let (f1, f2) = (factory.fake("p1"), factory.fake("p2"));
    h.send(Command::SetPresence {
        account: "corp:p2".into(),
        name: Some("dnd".into()),
    });
    until_ok("p2", || h.core.accounts_rows()[1].presence == "dnd").await;
    assert_eq!(h.core.accounts_rows()[0].presence, "busy");
    assert!(!f1.calls().iter().any(|c| c.starts_with("set_presence")));
    h.send(Command::SetPresence {
        account: String::new(),
        name: None,
    });
    until_ok("auto", || {
        h.core
            .accounts_rows()
            .iter()
            .all(|r| r.presence == "available")
    })
    .await;
    assert!(f1.calls().contains(&"set_presence None".to_string()));
    let before = f2.calls().len();
    h.send(Command::SetPresence {
        account: String::new(),
        name: Some("nonsense".into()),
    });
    h.idle().await;
    assert_eq!(f2.calls().len(), before, "unknown names are ignored");
}

#[tokio::test]
async fn send_shows_pending_then_confirms_and_a_failure_is_marked() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("send", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    let (tx, rx) = oneshot::channel();
    *f.send_gate.lock().unwrap() = Some(rx);
    h.send(send_cmd("corp:p1", "c1", "hello demo"));
    until_ok("pending", || {
        h.core.message_rows().last().is_some_and(|m| m.pending)
    })
    .await;
    tx.send(()).unwrap();
    until_ok("confirmed", || {
        h.core
            .message_rows()
            .last()
            .is_some_and(|m| !m.pending && !m.failed)
    })
    .await;
    *f.send_result.lock().unwrap() = Some(ErrorKind::Network);
    h.send(send_cmd("corp:p1", "c1", "lost"));
    until_ok("failed", || {
        h.core.message_rows().last().is_some_and(|m| m.failed)
    })
    .await;
    assert!(!h.core.snapshot().error_text.is_empty());
}

#[tokio::test]
async fn device_code_sign_in_adds_an_account_with_suggestions_and_stores_it() {
    let factory = FakeFactory::new(&[]);
    let h = start("signin-code", &factory);
    h.idle().await;
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: "https://cloud.example.invalid".into(),
    });
    let s = h.until("waiting", |s| s.sign_in_state == "waiting").await;
    assert_eq!(
        (
            s.sign_in_url.as_str(),
            s.sign_in_code.as_str(),
            s.sign_in_backend.as_str()
        ),
        ("https://sign-in.example/device", "ABCD-1234", "corp")
    );
    // The profile name is generated, never given by the person; the server is passed as an option.
    let (profile, options) = factory.options.lock().unwrap()[0].clone();
    assert!(
        profile.starts_with("acct-") && profile.len() == 17,
        "{profile}"
    );
    assert_eq!(
        options.get("server").map(String::as_str),
        Some("https://cloud.example.invalid")
    );
    assert!(
        h.core.accounts_rows().is_empty(),
        "no account before the sign-in is done"
    );
    let f = factory.newest();
    factory.finish_sign_in(Ok(account(
        "a9",
        "Demo Gamma <gamma@fabrikam.example.invalid>",
    )));
    let s = h.until("done", |s| s.sign_in_state == "done").await;
    assert_eq!(s.last_added_account, format!("corp:{profile}"));
    assert!(s.signed_in);
    until_ok("events", || f.has_events()).await;
    let row = h.core.accounts_rows().remove(0);
    assert_eq!(row.account_id, format!("corp:{profile}"));
    assert_eq!(row.name, "Demo Gamma <gamma@fabrikam.example.invalid>");
    assert_eq!(row.label, "Cloud", "the server names the account");
    assert_eq!(row.abbr, "CL");
    assert!(
        f.calls().contains(&"begin DeviceCode Work".to_string())
            && f.calls().contains(&"complete None".to_string())
    );
    until_ok("stored", || {
        h.dir.join("gui-accounts.json").exists()
            && read_json(&h.dir.join("gui-accounts.json"))["accounts"][0]["profile"]
                == profile.as_str()
    })
    .await;
    // The person renames it; the store follows.
    h.send(Command::RenameAccount(
        row.account_id.clone(),
        "My cloud".into(),
    ));
    until_ok("renamed", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"][0]["label"] == "My cloud"
    })
    .await;
}

#[tokio::test]
async fn a_second_account_of_the_same_backend_is_added_next_to_the_first() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("signin-second", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Personal,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    factory.finish_sign_in(Ok(account("other", "Demo Other")));
    h.until("done", |s| s.sign_in_state == "done").await;
    until_ok("two", || h.core.accounts_rows().len() == 2).await;
    assert_eq!(
        h.core.accounts_rows()[0].account_id,
        "corp:p1",
        "the first stays first"
    );
    assert!(factory.options.lock().unwrap()[0].1.is_empty());
}

#[tokio::test]
async fn an_account_that_exists_already_is_refused() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("signin-dup", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Personal,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    factory.finish_sign_in(Ok(account("p1-acct", "Demo p1")));
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert_eq!(s.error_text, "This account is already added.");
    assert_eq!(h.core.accounts_rows().len(), 1);
}

#[tokio::test]
async fn a_failed_or_cancelled_sign_in_leaves_no_account_and_no_stored_sign_in() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("signin-fail", &factory);
    h.ready(&["p1"]).await;
    // Declined by the person.
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let f = factory.newest();
    factory.finish_sign_in(Err(ErrorKind::SignInDeclined));
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert_eq!(s.error_text, "The sign-in was declined.");
    assert_eq!(h.core.accounts_rows().len(), 1);
    // Cancel while waiting: the instance is dropped and what it signed in is signed out.
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    h.until("waiting again", |s| s.sign_in_state == "waiting")
        .await;
    let g = factory.newest();
    assert!(!Arc::ptr_eq(&f, &g));
    *g.accounts.lock().unwrap() = Ok(vec![account("late", "Late")]);
    h.send(Command::CancelSignIn);
    h.until("idle", |s| s.sign_in_state == "idle").await;
    until_ok("signed out", || {
        g.calls().contains(&"sign_out late".to_string())
    })
    .await;
    assert_eq!(h.account_ids(), ["corp:p1"]);
    assert!(
        !factory
            .fake("p1")
            .calls()
            .iter()
            .any(|c| c.starts_with("sign_out")),
        "the existing account is left alone"
    );
    // A begin error.
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.begin_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    let s = h
        .until("begin failed", |s| s.sign_in_state == "failed")
        .await;
    assert_eq!(
        s.error_text,
        "The service could not be reached. Check your connection."
    );
    h.send(Command::CancelSignIn);
    let s = h.until("cleared", |s| s.sign_in_state == "idle").await;
    assert_eq!(s.error_text, "");
}

#[tokio::test]
async fn browser_sign_in_asks_for_the_address_once() {
    let factory = FakeFactory::new(&[]);
    *factory.setup.lock().unwrap() =
        Some(Box::new(|f| f.prompt.lock().unwrap().needs_response = true));
    let h = start("signin-browser", &factory);
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Personal,
        browser: true,
        server: String::new(),
    });
    let s = h.until("browser", |s| s.sign_in_state == "browser").await;
    assert_eq!(
        (s.sign_in_url.as_str(), s.sign_in_code.as_str()),
        ("https://sign-in.example/device", "")
    );
    let f = factory.newest();
    assert!(f.calls().contains(&"begin Browser Personal".to_string()));
    h.send(Command::CompleteSignIn(Some(
        "https://back.example/?code=1".into(),
    )));
    // A second address while the exchange runs does not start another.
    h.send(Command::CompleteSignIn(Some(
        "https://back.example/?code=2".into(),
    )));
    until_ok("completing", || {
        f.calls().iter().any(|c| c.starts_with("complete"))
    })
    .await;
    factory.finish_sign_in(Ok(account("a1", "Demo Gamma")));
    h.until("done", |s| s.sign_in_state == "done").await;
    assert_eq!(
        f.calls()
            .iter()
            .filter(|c| c.starts_with("complete"))
            .count(),
        1
    );
    assert!(
        f.calls()
            .contains(&"complete Some(\"https://back.example/?code=1\")".to_string())
    );
}

#[tokio::test]
async fn a_sign_in_that_needs_a_server_asks_for_one() {
    let factory = FakeFactory::new(&[]);
    let h = start("signin-server", &factory);
    // `corp` needs no server, so the option is simply not set.
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: "  ".into(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    assert!(factory.options.lock().unwrap()[0].1.is_empty());
    assert!(BackendInfo::of("talk").needs_server && BackendInfo::of("talk").kinds.is_empty());
    let m = BackendInfo::of("matrix");
    assert!(m.needs_server && m.needs_password && m.kinds.is_empty());
    // Mattermost takes the same form: a server, a user and a password (or a token).
    let t = BackendInfo::of("teamserver");
    assert!(t.needs_server && t.needs_password && t.kinds.is_empty() && !t.stepwise);
    assert!(!BackendInfo::of("talk").needs_password && !BackendInfo::of("corp").needs_password);
}

#[tokio::test]
async fn sign_out_removes_only_that_account() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("signout", &factory);
    h.ready(&["p1", "p2"]).await;
    h.select("corp:p1", "c1");
    h.until("sel", |s| s.current_account_id == "corp:p1").await;
    h.send(Command::SignOut("corp:p1".into()));
    h.until("gone", |s| s.current_key.is_empty()).await;
    until_ok("one left", || h.account_ids() == ["corp:p2"]).await;
    assert!(
        factory
            .fake("p1")
            .calls()
            .contains(&"sign_out p1-acct".to_string())
    );
    assert!(
        !factory
            .fake("p2")
            .calls()
            .iter()
            .any(|c| c.starts_with("sign_out"))
    );
    assert!(h.core.snapshot().signed_in);
    until_ok("store", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"]
            .as_array()
            .is_some_and(|a| a.len() == 1)
    })
    .await;
    h.send(Command::SignOut("corp:p2".into()));
    h.until("none", |s| !s.signed_in).await;
    assert!(h.core.conversation_rows().is_empty());
}

#[tokio::test]
async fn areas_are_created_stored_and_survive_a_restart() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("areas", &factory);
    h.ready(&["p1", "p2"]).await;
    let id = h.core.create_area("Work");
    assert!(id.starts_with("area-"));
    assert_eq!(h.core.create_area("  "), "");
    h.send(Command::SetAccountArea("corp:p1".into(), id.clone()));
    h.send(Command::SelectArea(id.clone()));
    let s = h.until("area", |s| s.current_area == id).await;
    assert_eq!(s.current_area, id);
    assert!(
        h.core
            .conversation_rows()
            .iter()
            .all(|c| c.account_id == "corp:p1")
    );
    until_ok("stored", || {
        let d = read_json(&h.dir.join("gui-accounts.json"));
        d["areas"][0]["name"] == "Work" && d["accounts"][0]["area"] == id.as_str()
    })
    .await;
    // A new core on the same files has the area and the assignment.
    let factory2 = FakeFactory::new(&["p1", "p2"]);
    let again = start_in(h.dir.clone(), &factory2, |_, _| {});
    again.ready(&["p1", "p2"]).await;
    assert_eq!(again.core.areas_rows()[0].name, "Work");
    assert_eq!(again.core.areas_rows()[0].account_count, 1);
    again.send(Command::DeleteArea(id.clone()));
    until_ok("unassigned", || {
        again.core.accounts_rows()[0].area_id.is_empty()
    })
    .await;
    until_ok("store", || {
        read_json(&again.dir.join("gui-accounts.json"))["areas"]
            .as_array()
            .is_some_and(Vec::is_empty)
    })
    .await;
}

#[tokio::test]
async fn delete_all_signs_out_every_account_and_removes_every_local_file() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let profile_dirs = temp_dir("wipe-profiles");
    let (d1, d2) = (profile_dirs.join("p1"), profile_dirs.join("p2"));
    let (e1, e2) = (d1.clone(), d2.clone());
    let root = profile_dirs.to_path_buf();
    let h = start_with("wipe-all", &factory, move |c, dir| {
        c.paths.profile_dir = Some(Arc::new(move |_, p| match p {
            "p1" => Some(e1.clone()),
            "p2" => Some(e2.clone()),
            _ => None,
        }));
        c.paths.roots.push(root);
        std::fs::write(dir.join("chat-names.json"), "{}").unwrap();
    });
    h.ready(&["p1", "p2"]).await;
    for d in [&d1, &d2] {
        std::fs::create_dir_all(d.join("cache")).unwrap();
        std::fs::write(d.join("cache").join("x"), "x").unwrap();
    }
    h.send(Command::SetTheme("dark".into()));
    factory.fake("p1").emit(Event::Traffic(record(
        super::state::now_ms(),
        "h.example.invalid",
    )));
    h.send(Command::SetLoadExternalOnClick(false));
    until_ok("files", || {
        ["gui.json", "gui-accounts.json", "traffic.jsonl"]
            .iter()
            .all(|f| h.dir.join(f).exists())
    })
    .await;
    h.idle().await;
    h.send(Command::DeleteAllLocalData);
    until_ok("empty", || {
        !h.core.snapshot().signed_in && !h.core.snapshot().busy
    })
    .await;
    for p in ["p1", "p2"] {
        assert!(
            factory
                .fake(p)
                .calls()
                .contains(&format!("sign_out {p}-acct")),
            "{p}"
        );
    }
    for f in [
        "gui.json",
        "gui-accounts.json",
        "traffic.jsonl",
        "chat-names.json",
    ] {
        assert!(!h.dir.join(f).exists(), "{f}");
    }
    assert!(!d1.exists() && !d2.exists());
    assert!(
        profile_dirs.exists() && h.dir.exists(),
        "the roots themselves stay"
    );
    let s = h.core.snapshot();
    assert_eq!(
        (
            s.theme.as_str(),
            s.load_external_on_click,
            s.error_text.as_str()
        ),
        ("system", true, "")
    );
    assert!(
        h.core.areas_rows().is_empty()
            && h.core.traffic_rows().is_empty()
            && h.core.conversation_rows().is_empty()
    );
}

#[tokio::test]
async fn delete_all_refuses_paths_outside_the_injected_roots() {
    let factory = FakeFactory::new(&["p1"]);
    let elsewhere = temp_dir("wipe-elsewhere");
    let precious = elsewhere.join("precious.json");
    std::fs::write(&precious, "keep").unwrap();
    let target = precious.clone();
    let h = start_with("wipe-outside", &factory, move |c, dir| {
        // A hook that points out of the roots must not delete anything.
        c.paths.extra.push(target);
        std::fs::write(dir.join("chat-names.json"), "{}").unwrap();
    });
    h.ready(&["p1"]).await;
    h.send(Command::SetTheme("dark".into()));
    until_ok("settings", || h.dir.join("gui.json").exists()).await;
    h.send(Command::DeleteAllLocalData);
    let s = h
        .until("answered", |s| !s.error_text.is_empty() && !s.busy)
        .await;
    assert!(precious.exists(), "outside the roots: untouched");
    assert!(
        h.dir.join("chat-names.json").exists() && h.dir.join("gui.json").exists(),
        "nothing was deleted at all"
    );
    assert!(s.signed_in, "and nobody was signed out");
    assert!(
        !factory
            .fake("p1")
            .calls()
            .iter()
            .any(|c| c.starts_with("sign_out")),
        "the check comes before the first sign-out"
    );
}

#[tokio::test]
async fn no_paths_means_nothing_is_written() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("nopaths", &factory, |c, _| c.paths = LocalPaths::default());
    h.ready(&["p1"]).await;
    h.send(Command::SetTheme("dark".into()));
    h.send(Command::RenameAccount("corp:p1".into(), "X".into()));
    h.idle().await;
    assert_eq!(std::fs::read_dir(&h.dir).unwrap().count(), 0);
}

#[tokio::test]
async fn language_and_theme_are_saved_atomically_and_overrides_are_not_saved() {
    let factory = FakeFactory::new(&[]);
    let h = start_with("lang", &factory, |c, _| {
        c.language_override = Some("de".into());
        c.theme_override = Some("solarized-light".into());
        c.accent_override = Some("#C2570C".into());
    });
    let s = h.core.snapshot();
    assert_eq!(
        (s.language.as_str(), s.theme.as_str(), s.accent.as_str()),
        ("de", "solarized-light", "#c2570c")
    );
    assert_eq!(h.core.tr("presence-dnd", None), "Nicht stören");
    h.send(Command::SetLanguage("en".into()));
    h.send(Command::SetLanguage("xx".into()));
    h.send(Command::SetTheme("dark".into()));
    h.send(Command::SetTheme("neon".into()));
    h.send(Command::SetAccent("not a colour".into()));
    h.send(Command::SetAccent("ABC".into()));
    let s = h
        .until("changed", |s| {
            s.language == "en" && s.theme == "dark" && s.accent == "#aabbcc"
        })
        .await;
    assert_eq!(s.revision, 2);
    let path = h.dir.join("gui.json");
    until_ok("saved", || Settings::load(&path, None).accent == "#aabbcc").await;
    assert_eq!(Settings::load(&path, None).language, "en");
    assert_eq!(Settings::load(&path, None).theme, "dark");
    h.send(Command::SetAccent(String::new()));
    until_ok("reset", || Settings::load(&path, None).accent.is_empty()).await;
    until_ok("no temporary file", || !h.dir.join("gui.json.tmp").exists()).await;
}

#[tokio::test]
async fn the_settings_file_is_read_at_the_start() {
    let factory = FakeFactory::new(&[]);
    let h = start_with("settings-read", &factory, |c, dir| {
        std::fs::write(
            dir.join("gui.json"),
            r##"{"language":"fr","theme":"high-contrast-dark","accent":"#3A6593","loadExternalOnClick":false,"notificationHideContent":true}"##,
        )
        .unwrap();
        c.language_override = None;
    });
    let s = h.core.snapshot();
    assert_eq!(
        (s.language.as_str(), s.theme.as_str(), s.accent.as_str()),
        ("fr", "high-contrast-dark", "#3a6593")
    );
    assert!(!s.load_external_on_click && s.notification_hide_content && !s.require_quantum_safe);
    h.send(Command::UnlockExternal {
        account: "corp:x".into(),
        conversation: "c".into(),
        message: "m".into(),
    });
    assert!(
        h.core.external_allowed("corp:x", "c", "m"),
        "off: everything loads"
    );
}

#[tokio::test]
async fn busy_is_set_while_a_request_runs() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("busy", &factory);
    h.ready(&["p1"]).await;
    h.idle().await;
    h.select("corp:p1", "c1");
    h.until("done", |s| !s.busy && !s.current_key.is_empty())
        .await;
    assert!(!h.core.snapshot().busy);
}

/// A test that forgot to isolate the XDG folders fails instead of using the real profile.
#[test]
#[should_panic(expected = "must not use the real profile")]
fn standard_paths_of_the_real_home_panic_in_test_builds() {
    let home = std::env::var("HOME").expect("HOME is set");
    let _ = LocalPaths::standard(&|k: &str| (k == "HOME").then(|| home.clone()));
}

#[test]
fn standard_paths_follow_xdg_and_stay_inside_whinchats_directories() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        }
    };
    let p = LocalPaths::standard(&env(&[("XDG_CONFIG_HOME", "/x/cfg"), ("HOME", "/home/u")]));
    assert_eq!(p.settings, Some("/x/cfg/whinchat/gui.json".into()));
    assert_eq!(p.store, Some("/x/cfg/whinchat/gui-accounts.json".into()));
    assert_eq!(p.traffic, Some("/x/cfg/whinchat/traffic.jsonl".into()));
    assert!(p.roots.contains(&"/x/cfg/whinchat".into()));
    assert!(p.roots.contains(&"/home/u/.local/share/whinchat".into()));
    assert!(p.roots.contains(&"/home/u/.cache/whinchat".into()));
    assert!(
        p.roots.iter().all(|r| r.ends_with("whinchat")),
        "never a whole home or config directory"
    );
    let rel = LocalPaths::standard(&env(&[
        ("XDG_CONFIG_HOME", "relative"),
        ("HOME", "/home/u"),
    ]));
    assert_eq!(
        rel.settings,
        Some("/home/u/.config/whinchat/gui.json".into())
    );
    assert!(LocalPaths::standard(&env(&[])).settings.is_none());
}

// ---- adoption, profile clean-up, policy at creation ----

#[tokio::test]
async fn sign_ins_from_before_the_interface_become_accounts_at_the_first_start() {
    // The first account's profile (`""`) and a named one, and no account store yet.
    let factory = FakeFactory::new(&["", "named"]);
    let h = start("adopt", &factory);
    h.ready(&["", "named"]).await;
    assert_eq!(h.account_ids(), ["corp:", "corp:named"]);
    let rows = h.core.accounts_rows();
    assert_eq!(rows[0].label, "Demo");
    assert_eq!(rows[1].label, "Demo named");
    for r in &rows {
        assert!(r.color.starts_with('#') && !r.abbr.is_empty() && r.area_id.is_empty());
    }
    assert_ne!(rows[0].color, rows[1].color);
    // Stored, so the choices of the person stay at the next start.
    until_ok("store", || {
        h.dir.join("gui-accounts.json").exists()
            && read_json(&h.dir.join("gui-accounts.json"))["accounts"]
                .as_array()
                .is_some_and(|a| a.len() == 2)
    })
    .await;
    h.send(Command::RenameAccount("corp:".into(), "Mine".into()));
    until_ok("renamed", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"][0]["label"] == "Mine"
    })
    .await;
    let again = start_in(h.dir.clone(), &FakeFactory::new(&["", "named"]), |_, _| {});
    again.ready(&["", "named"]).await;
    assert_eq!(again.core.accounts_rows()[0].label, "Mine");
    // Nothing of this removes a profile.
    assert!(factory.removed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_profile_without_a_sign_in_is_no_account_and_nothing_is_removed() {
    // Listed (a folder is there) but not signed in.
    let factory = FakeFactory::new(&["left"]);
    factory.signed_in.lock().unwrap().clear();
    let h = start("adopt-none", &factory);
    h.idle().await;
    until_ok("tried", || factory.made() == ["left"]).await;
    h.idle().await;
    assert!(h.account_ids().is_empty() && h.core.snapshot().error_text.is_empty());
    assert!(factory.removed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_cancelled_or_duplicate_sign_in_removes_its_profile() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("signin-clean", &factory);
    h.ready(&["p1"]).await;
    let begin = |h: &Harness| {
        h.send(Command::BeginSignIn {
            backend: "corp".into(),
            kind: AccountKind::Work,
            browser: false,
            server: String::new(),
        });
    };
    let mut profiles = Vec::new();
    // Declined, cancelled, a begin error, a duplicate.
    begin(&h);
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    profiles.push(factory.options.lock().unwrap().last().unwrap().0.clone());
    factory.finish_sign_in(Err(ErrorKind::SignInDeclined));
    h.until("failed", |s| s.sign_in_state == "failed").await;
    begin(&h);
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    profiles.push(factory.options.lock().unwrap().last().unwrap().0.clone());
    h.send(Command::CancelSignIn);
    h.until("idle", |s| s.sign_in_state == "idle").await;
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.begin_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    begin(&h);
    h.until("failed", |s| s.sign_in_state == "failed").await;
    profiles.push(factory.options.lock().unwrap().last().unwrap().0.clone());
    *factory.setup.lock().unwrap() = None;
    h.send(Command::CancelSignIn);
    h.until("idle", |s| s.sign_in_state == "idle").await;
    begin(&h);
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    profiles.push(factory.options.lock().unwrap().last().unwrap().0.clone());
    factory.finish_sign_in(Ok(account("p1-acct", "Demo p1")));
    h.until("duplicate", |s| s.sign_in_state == "failed").await;
    until_ok("removed", || {
        let removed = factory.removed.lock().unwrap();
        profiles.iter().all(|p| removed.contains(p))
    })
    .await;
    assert!(
        !factory.removed.lock().unwrap().iter().any(|p| p == "p1"),
        "the running account keeps its profile"
    );
    assert_eq!(h.account_ids(), ["corp:p1"]);
}

#[tokio::test]
async fn removing_an_account_removes_its_profile_but_never_the_first_accounts() {
    let factory = FakeFactory::new(&["", "p2"]);
    let h = start("signout-profile", &factory);
    h.ready(&["", "p2"]).await;
    h.send(Command::SignOut("corp:p2".into()));
    until_ok("removed", || {
        *factory.removed.lock().unwrap() == ["p2".to_string()]
    })
    .await;
    h.send(Command::SignOut("corp:".into()));
    until_ok("gone", || h.account_ids().is_empty()).await;
    h.idle().await;
    assert!(
        factory
            .fake("")
            .calls()
            .contains(&"sign_out -acct".to_string())
    );
    assert_eq!(*factory.removed.lock().unwrap(), ["p2"]);
}

#[tokio::test]
async fn delete_all_removes_every_profile_but_the_first_accounts() {
    let factory = FakeFactory::new(&["", "p2"]);
    let other = temp_dir("wipe-first");
    let inside = other.join("p2");
    std::fs::create_dir_all(&inside).unwrap();
    let (i, root) = (inside.clone(), other.to_path_buf());
    let h = start_with("wipe-first-run", &factory, move |c, _| {
        c.paths.profile_dir = Some(Arc::new(move |_, p| (!p.is_empty()).then(|| i.clone())));
        c.paths.roots.push(root);
    });
    h.ready(&["", "p2"]).await;
    h.send(Command::DeleteAllLocalData);
    h.until("empty", |s| !s.signed_in && !s.busy).await;
    assert_eq!(*factory.removed.lock().unwrap(), ["p2"]);
    assert!(!inside.exists());
}

#[tokio::test]
async fn the_policy_is_in_force_from_the_creation_of_an_instance_also_for_a_new_account() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("policy-create", &factory, |_, dir| {
        std::fs::write(dir.join("gui.json"), r#"{"requireQuantumSafe": true}"#).unwrap();
    });
    h.ready(&["p1"]).await;
    // A restored instance gets the global switch and its stored choice.
    let (profile, options) = factory.options.lock().unwrap()[0].clone();
    assert_eq!(profile, "p1");
    assert_eq!(
        option::policy(&options),
        SecurityPolicy {
            allow_unprotected: false,
            require_quantum_safe: true
        }
    );
    // The account being added: nothing unprotected, the global switch on.
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: "https://cloud.example.invalid".into(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let options = factory.options.lock().unwrap().last().unwrap().1.clone();
    assert_eq!(
        option::policy(&options),
        SecurityPolicy {
            allow_unprotected: false,
            require_quantum_safe: true
        }
    );
    assert!(options.contains_key(option::SERVER));
}

#[test]
fn the_same_user_on_two_servers_is_two_accounts() {
    let mut s = state();
    let meta = |profile: &str, server: &str| {
        let mut m = AccountMeta::new("corp", profile);
        s.complete_meta(&mut m, Some(server), "Demo Alpha");
        m
    };
    let (a, b, c) = (
        meta("p1", "one.example.invalid"),
        meta("p2", "two.example.invalid"),
        meta("p3", "ONE.example.invalid"),
    );
    assert!(s.add_slot(a, account("alice", "Demo Alpha"), all_caps(), sheet()));
    assert!(s.add_slot(b, account("alice", "Demo Alpha"), all_caps(), sheet()));
    assert!(
        !s.add_slot(c, account("alice", "Demo Alpha"), all_caps(), sheet()),
        "same user on the same server, whatever the case"
    );
    // The server is part of the store.
    let data = s.store_data();
    assert_eq!(
        data.accounts[1].server.as_deref(),
        Some("two.example.invalid")
    );
    assert_eq!(StoreData::from_json_str(&data.to_json_string()), data);
}

#[test]
fn a_message_goes_only_to_the_conversation_it_was_written_for() {
    let (mut s, a, b) = two_accounts();
    s.select(&b, "c1").unwrap();
    assert!(s.begin_send(&a, "c1", "wrong account").is_none());
    assert!(s.begin_send(&b, "c9", "wrong conversation").is_none());
    assert!(s.message_rows().is_empty());
    let job = s.begin_send(&b, "c1", "right").unwrap();
    assert_eq!(job.conversation.0, "c1");
    s.select(&b, "c9").unwrap();
    assert!(
        s.begin_send(&b, "c1", "late").is_none(),
        "selection moved on"
    );
}

#[test]
fn history_tells_whether_it_was_shown() {
    let (mut s, a, _) = two_accounts();
    let job = s.select(&a, "c1").unwrap();
    s.select(&a, "c2").unwrap();
    assert!(!s.set_history(&a, &job.conversation, &[msg("c1", "m", "x", false, 1)]));
    assert!(s.set_history(&a, &ConversationId("c2".into()), &[]));
}

#[test]
fn every_state_without_a_working_connection_forgets_the_protection() {
    let (mut s, a, _) = two_accounts();
    let level = |s: &State| s.accounts_rows().remove(0).level;
    for state in [
        AccState::Connecting,
        AccState::Reconnecting,
        AccState::Offline,
    ] {
        s.set_security(&a, None, info(true, true, true));
        s.set_security(&a, Some("c1"), info(true, true, true));
        s.set_accounts_state(&a, state);
        assert_eq!(level(&s), "unknown", "{state:?}");
        assert_eq!(s.conversation_rows().last().unwrap().level, "unknown");
    }
    s.set_security(&a, None, info(true, true, true));
    s.set_accounts_state(&a, AccState::Connected);
    assert_eq!(level(&s), "quantum", "a working connection keeps it");
    s.begin_connect(&a);
    assert_eq!(level(&s), "unknown");
}

#[tokio::test]
async fn a_read_receipt_goes_out_only_for_a_history_that_was_shown() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("read-receipt", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    let marked = |c: &str| f.calls().contains(&format!("mark_read {c}"));
    // The history cannot be loaded.
    *f.messages_error.lock().unwrap() = Some(ErrorKind::Network);
    h.select("corp:p1", "c1");
    until_ok("asked", || {
        f.calls().contains(&"messages c1 50".to_string())
    })
    .await;
    h.idle().await;
    assert!(!marked("c1"));
    *f.messages_error.lock().unwrap() = None;
    // Another conversation is selected while the history loads.
    let open = Fake::hold(&f.messages_gate);
    h.select("corp:p1", "c1");
    until_ok("loading", || {
        f.calls().iter().filter(|c| *c == "messages c1 50").count() == 2
    })
    .await;
    h.select("corp:p1", "c2");
    until_ok("c2 loaded", || marked("c2")).await;
    open.send(()).unwrap();
    h.idle().await;
    assert!(!marked("c1"), "c1 was never shown");
    // The selected one is read as before.
    h.select("corp:p1", "c1");
    until_ok("c1 read", || marked("c1")).await;
}

#[tokio::test]
async fn policy_changes_reach_the_backend_in_order_and_the_last_one_wins() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("policy-order", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    let open = Fake::hold(&f.policy_gate);
    h.send(Command::SetAllowUnprotected("corp:p1".into(), true));
    until_ok("first start", || {
        f.calls()
            .iter()
            .filter(|c| *c == "set_security_policy")
            .count()
            == 2
    })
    .await;
    h.send(Command::SetAllowUnprotected("corp:p1".into(), false));
    tokio::time::sleep(Duration::from_millis(60)).await;
    open.send(()).unwrap();
    h.idle().await;
    let allowed: Vec<bool> = f
        .policies
        .lock()
        .unwrap()
        .iter()
        .map(|p| p.allow_unprotected)
        .collect();
    assert_eq!(allowed, [false, true, false]);
    assert!(!f.policy.lock().unwrap().allow_unprotected);
}

#[tokio::test]
async fn a_privacy_error_is_shown_and_the_settings_are_read_when_they_are_sent() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("privacy-error", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    *f.privacy_error.lock().unwrap() = Some(ErrorKind::Network);
    h.send(Command::SetReadReceipts("corp:p1".into(), false));
    h.until("shown", |s| !s.error_text.is_empty()).await;
    *f.privacy_error.lock().unwrap() = None;
    h.send(Command::ClearError);
    h.send(Command::SetReadReceipts("corp:p1".into(), true));
    h.send(Command::SetReadReceipts("corp:p1".into(), false));
    h.idle().await;
    until_ok("last value", || {
        f.privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| !p.read_receipts)
    })
    .await;
    assert_eq!(h.core.snapshot().error_text, "");
}

#[tokio::test]
async fn a_start_that_is_under_way_when_the_account_is_removed_runs_no_event_reader() {
    let factory = FakeFactory::new(&["p1"]);
    let hold = Arc::new(Mutex::new(None));
    let slot = hold.clone();
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *slot.lock().unwrap() = Some(Fake::hold(&f.events_gate));
    }));
    let h = start("start-then-signout", &factory);
    until_ok("instance", || !factory.made().is_empty()).await;
    let f = factory.fake("p1");
    until_ok("events asked", || f.calls().contains(&"events".to_string())).await;
    h.send(Command::SignOut("corp:p1".into()));
    until_ok("gone", || h.account_ids().is_empty()).await;
    hold.lock().unwrap().take().unwrap().send(()).unwrap();
    h.idle().await;
    until_ok("stream dropped", || {
        f.events_tx
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(mpsc::UnboundedSender::is_closed)
    })
    .await;
    assert!(h.account_ids().is_empty());
}

#[tokio::test]
async fn a_failed_load_or_a_policy_change_leaves_no_stale_protection() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("stale-level", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    until_ok("level", || h.core.accounts_rows()[0].level == "encrypted").await;
    // The next start cannot read the protection (another error than a refusal).
    f.security.lock().unwrap().clear();
    h.send(Command::SetRequireQuantumSafe(true));
    until_ok("unknown", || h.core.accounts_rows()[0].level == "unknown").await;
    h.idle().await;
    assert_eq!(h.core.accounts_rows()[0].level, "unknown");
}

#[test]
fn a_blocked_account_stays_blocked_until_it_connects_again() {
    let (mut s, a, _) = two_accounts();
    let row = |s: &State| s.accounts_rows().remove(0);
    s.select(&a, "c1").unwrap();
    s.account_failed(&a, ErrorKind::InsecureConnection);
    // Late events, a late list, a late selection and a late send change nothing.
    s.apply_event(&a, Event::Connection(ConnectionState::Connected));
    s.apply_event(&a, Event::Connection(ConnectionState::Reconnecting));
    s.apply_event(&a, Event::Message(msg("c1", "m9", "x", false, 5)));
    s.set_conversations(&a, vec![conv("c1", "Again", Some(1))]);
    s.set_security(&a, None, info(true, true, true));
    assert_eq!(
        (row(&s).state.as_str(), row(&s).level.as_str()),
        ("blocked", "unprotected")
    );
    assert_eq!(row(&s).unread, 0);
    assert!(s.conversation_rows().iter().all(|c| c.account_id != a));
    assert!(s.select(&a, "c1").is_none());
    assert!(s.begin_send(&a, "c1", "hi").is_none());
    s.set_accounts_state(&a, AccState::Offline);
    assert_eq!(row(&s).state, "blocked", "only a new start lifts it");
    s.begin_connect(&a);
    assert_eq!(row(&s).state, "connecting");
}

#[test]
fn an_account_that_is_gone_takes_no_events_and_no_conversations() {
    let (mut s, a, _) = two_accounts();
    s.remove_slot(&a);
    let applied = s.apply_event(&a, Event::Traffic(record(1, "h.example.invalid")));
    assert!(applied.traffic.is_none() && s.traffic_rows().is_empty());
    s.apply_event(&a, Event::Message(msg("c1", "m1", "x", false, 5)));
    s.apply_event(
        &a,
        Event::Unread {
            conversation: ConversationId("c1".into()),
            count: 3,
        },
    );
    let mut c = conv("c1", "Old", None);
    c.unread = 4;
    s.set_conversations(&a, vec![c]);
    assert_eq!(s.snapshot().all_unread, 0);
    assert_eq!(s.store_data().accounts.len(), 1);
}

#[tokio::test]
async fn delete_all_also_removes_the_cache_and_the_download_history() {
    let factory = FakeFactory::new(&["p1"]);
    let outside = temp_dir("wipe-app-dirs");
    let (cache, state) = (outside.join("cache"), outside.join("state"));
    let (c, s, root) = (cache.clone(), state.clone(), outside.to_path_buf());
    let h = start_with("wipe-app-dirs-cfg", &factory, move |cfg, _| {
        std::fs::create_dir_all(c.join("sub")).unwrap();
        std::fs::write(c.join("sub").join("body"), "x").unwrap();
        std::fs::write(c.join("index"), "x").unwrap();
        std::fs::create_dir_all(&s).unwrap();
        std::fs::write(s.join("downloads.json"), "[]").unwrap();
        std::fs::write(s.join("other"), "keep").unwrap();
        cfg.paths.contents.push(c);
        cfg.paths.extra.push(s.join("downloads.json"));
        cfg.paths.roots.push(root);
    });
    h.ready(&["p1"]).await;
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || {
        !h.core.snapshot().signed_in && !cache.join("index").exists()
    })
    .await;
    assert!(cache.exists() && std::fs::read_dir(&cache).unwrap().count() == 0);
    assert!(!state.join("downloads.json").exists());
    assert!(
        state.join("other").exists(),
        "only what Whinchat wrote there"
    );
}

#[test]
fn the_standard_places_cover_cache_and_state_without_deleting_a_whole_directory() {
    let var = |k: &str| match k {
        "HOME" => Some("/home/u".to_string()),
        "XDG_STATE_HOME" => Some("/x/state".to_string()),
        _ => None,
    };
    let p = LocalPaths::standard(&var);
    assert_eq!(p.contents, [PathBuf::from("/home/u/.cache/whinchat")]);
    assert!(p.extra.contains(&"/x/state/whinchat/downloads.json".into()));
    assert!(p.roots.contains(&"/x/state/whinchat".into()));
    assert!(p.roots.iter().all(|r| r.ends_with("whinchat")));
}

#[tokio::test]
async fn delete_all_that_cannot_sign_out_reports_it_and_keeps_the_files() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("wipe-partial", &factory);
    h.ready(&["p1", "p2"]).await;
    *factory.fake("p1").sign_out_error.lock().unwrap() = Some(ErrorKind::Service);
    h.send(Command::SetTheme("dark".into()));
    until_ok("files", || {
        h.dir.join("gui.json").exists() && h.dir.join("gui-accounts.json").exists()
    })
    .await;
    h.send(Command::DeleteAllLocalData);
    let s = h
        .until("reported", |s| !s.error_text.is_empty() && !s.busy)
        .await;
    assert!(s.signed_in && s.theme == "dark", "nothing was reset");
    assert!(h.dir.join("gui.json").exists());
    assert_eq!(
        h.account_ids(),
        ["corp:p1"],
        "the signed-out account is gone"
    );
    assert!(!factory.removed.lock().unwrap().contains(&"p1".to_string()));
    // The account that stayed runs again.
    let f = factory.fake("p1");
    until_ok("restarted", || {
        f.calls().iter().filter(|c| *c == "events").count() == 2
    })
    .await;
    until_ok("stored", || {
        read_json(&h.dir.join("gui-accounts.json"))["accounts"]
            .as_array()
            .is_some_and(|a| a.len() == 1)
    })
    .await;
}

#[tokio::test]
async fn delete_all_drops_a_sign_in_that_is_under_way() {
    let factory = FakeFactory::new(&[]);
    let h = start("wipe-sign-in", &factory);
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let profile = factory.options.lock().unwrap().last().unwrap().0.clone();
    let f = factory.newest();
    *f.accounts.lock().unwrap() = Ok(vec![account("late", "Late")]);
    h.send(Command::DeleteAllLocalData);
    let s = h
        .until("idle", |s| s.sign_in_state == "idle" && !s.busy)
        .await;
    assert!(!s.signed_in);
    assert!(f.calls().contains(&"sign_out late".to_string()));
    assert!(factory.removed.lock().unwrap().contains(&profile));
    // Whatever the person does with the old prompt now changes nothing.
    h.send(Command::CompleteSignIn(Some(
        "https://x.example.invalid/".into(),
    )));
    let _ = factory
        .gates
        .lock()
        .unwrap()
        .pop()
        .map(|g| g.send(Ok(account("late", "Late"))));
    h.idle().await;
    assert!(h.account_ids().is_empty());
}

#[tokio::test]
async fn an_account_that_comes_up_during_delete_all_does_not_survive_it() {
    let factory = FakeFactory::new(&["p1"]);
    let open = Arc::new(Mutex::new(None));
    let slot = open.clone();
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *slot.lock().unwrap() = Some(Fake::hold(&f.accounts_gate));
    }));
    let h = start("wipe-restore", &factory);
    until_ok("restoring", || {
        factory.made().len() == 1 && factory.fake("p1").calls().contains(&"accounts".to_string())
    })
    .await;
    h.send(Command::SetTheme("dark".into()));
    until_ok("settings", || h.dir.join("gui.json").exists()).await;
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || !h.dir.join("gui.json").exists()).await;
    open.lock().unwrap().take().unwrap().send(()).unwrap();
    let f = factory.fake("p1");
    until_ok("signed out", || {
        f.calls().contains(&"sign_out p1-acct".to_string())
    })
    .await;
    until_ok("profile removed", || {
        factory.removed.lock().unwrap().contains(&"p1".to_string())
    })
    .await;
    h.idle().await;
    assert!(h.account_ids().is_empty());
    // Not at the end of the program either.
    h.core.shutdown();
    assert!(
        !h.dir.join("gui-accounts.json").exists(),
        "nothing written back"
    );
}

#[tokio::test]
async fn a_password_sign_in_hands_the_password_over_once_and_keeps_nothing() {
    let factory = FakeFactory::with_id(&[], "matrix");
    let h = start("password-sign-in", &factory);
    let info = h.core.snapshot().backends_json;
    assert!(info.contains(r#""id":"matrix""#) && info.contains(r#""needsPassword":true"#));
    let cmd = Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: " matrix.example.invalid ".into(),
        user: " demo ".into(),
        password: Password("Demo Secret 1".into()),
    };
    // The command never prints the password.
    assert!(!format!("{cmd:?}").contains("Demo Secret 1"));
    h.send(cmd);
    until_ok("the call", || !factory.made().is_empty()).await;
    let f = factory.newest();
    until_ok("the password", || !f.passwords.lock().unwrap().is_empty()).await;
    assert_eq!(
        *f.passwords.lock().unwrap(),
        [("demo".to_string(), "Demo Secret 1".to_string())]
    );
    // The server address went through the options, trimmed.
    assert_eq!(
        factory.options.lock().unwrap()[0]
            .1
            .get("server")
            .map(String::as_str),
        Some("matrix.example.invalid")
    );
    factory.finish_sign_in(Ok(account("a1", "Demo Delta")));
    let s = h.until("done", |s| s.sign_in_state == "done").await;
    // Nothing the interface can read holds the password.
    let all = format!("{s:?} {:?}", h.core.accounts_rows());
    assert!(!all.contains("Demo Secret 1"), "{all}");
    assert!(f.calls().iter().all(|c| !c.contains("Demo Secret 1")));
    let stored = std::fs::read_dir(&h.dir)
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect::<String>();
    assert!(
        !stored.contains("Demo Secret 1"),
        "no file holds the password"
    );
}

#[tokio::test]
async fn a_failed_password_sign_in_shows_the_error_and_leaves_no_profile() {
    let factory = FakeFactory::with_id(&[], "matrix");
    let h = start("password-sign-in-failed", &factory);
    h.send(Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: "matrix.example.invalid".into(),
        user: "demo".into(),
        password: Password("wrong".into()),
    });
    until_ok("the call", || !factory.made().is_empty()).await;
    factory.finish_sign_in(Err(ErrorKind::PermissionDenied));
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(!s.error_text.is_empty());
    until_ok("profile removed", || {
        !factory.removed.lock().unwrap().is_empty()
    })
    .await;
    assert!(h.account_ids().is_empty());
}

#[tokio::test]
async fn a_password_sign_in_needs_a_backend_that_asks_for_one_and_all_three_fields() {
    let factory = FakeFactory::with_id(&[], "matrix");
    let h = start("password-sign-in-refused", &factory);
    let attempt = |server: &str, user: &str, pw: &str| Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: server.into(),
        user: user.into(),
        password: Password(pw.into()),
    };
    for c in [
        attempt("", "demo", "x"),
        attempt("s.example.invalid", " ", "x"),
        attempt("s.example.invalid", "demo", ""),
    ] {
        h.send(c);
        h.until("refused", |s| s.sign_in_state == "failed").await;
        h.send(Command::CancelSignIn);
        h.until("idle", |s| s.sign_in_state == "idle").await;
    }
    assert!(factory.made().is_empty(), "no instance was made");
    // A backend that signs in another way is refused outright.
    let corp = FakeFactory::new(&[]);
    let h = start("password-sign-in-corp", &corp);
    h.send(Command::BeginPasswordSignIn {
        backend: "corp".into(),
        server: String::new(),
        user: "demo".into(),
        password: Password("x".into()),
    });
    h.until("refused", |s| s.sign_in_state == "failed").await;
    assert!(corp.made().is_empty());
}

/// The demo run (`--demo`): every account's capabilities reach the view QML reads, so the composer
/// shows voice messages, polls and the formatting its level has.
#[tokio::test]
async fn demo_accounts_publish_their_capabilities_to_the_messaging_view() {
    use crate::core::demo::DemoFactory;
    let dir = temp_dir("demo-caps");
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = changes.clone();
    let core = Core::start(
        &tokio::runtime::Handle::current(),
        CoreConfig {
            factories: vec![Arc::new(DemoFactory) as Arc<dyn BackendFactory>],
            paths: LocalPaths::beside(dir.join("gui.json"), Vec::new()),
            language_override: Some("en".into()),
            initial_store: Some(DemoFactory::seed()),
            ..CoreConfig::default()
        },
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let caps = |core: &Core| -> serde_json::Value {
        serde_json::from_str(&core.messaging_view().caps_json).unwrap()
    };
    until_ok("three accounts with capabilities", || {
        caps(&core).as_object().is_some_and(|o| o.len() == 3)
    })
    .await;
    // Settle: the connect sequence reads the capabilities again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let caps = caps(&core);
    let ids: Vec<_> = core
        .accounts_rows()
        .into_iter()
        .map(|r| r.account_id)
        .collect();
    let rich = |id: &str| {
        caps[id]["richText"]
            .as_object()
            .unwrap()
            .values()
            .filter(|v| **v == true)
            .count()
    };
    for id in &ids {
        assert_eq!(caps[id]["voiceMessages"], true, "{id}");
        assert_eq!(caps[id]["polls"], true, "{id}");
        assert_eq!(caps[id]["attachments"], true, "{id}");
    }
    let by_count: Vec<usize> = ids.iter().map(|i| rich(i)).collect();
    assert!(
        by_count[0] > by_count[1] && by_count[1] > 0 && by_count[2] == 0,
        "{by_count:?}"
    );
}
