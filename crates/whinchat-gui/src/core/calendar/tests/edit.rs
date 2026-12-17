//! The checks and the confirmation token of `edit`: pure, with explicit times.

use whinchat_protocol::{CalendarEvent, CalendarEventId, CalendarId};

use super::{DAY, NOW, at, busy};
use crate::core::calendar::edit::*;

fn draft() -> Draft {
    Draft {
        title: "Planning".into(),
        location: "Room 4".into(),
        start_ms: at(1),
        end_ms: at(2),
        all_day: false,
    }
}

#[test]
fn a_good_draft_passes_and_bad_ones_say_why() {
    assert_eq!(validate(&draft()), Ok(()));
    let bad = |f: &dyn Fn(&mut Draft)| {
        let mut d = draft();
        f(&mut d);
        validate(&d)
    };
    assert_eq!(bad(&|d| d.title = String::new()), Err(Refusal::Title));
    assert_eq!(bad(&|d| d.title = "  \t ".into()), Err(Refusal::Title));
    assert_eq!(bad(&|d| d.title = "a\nb".into()), Err(Refusal::Title));
    assert_eq!(bad(&|d| d.title = "a\u{7}".into()), Err(Refusal::Title));
    assert_eq!(bad(&|d| d.title = "x\u{85}y".into()), Err(Refusal::Title));
    assert_eq!(bad(&|d| d.location = "a\r".into()), Err(Refusal::Place));
    assert_eq!(bad(&|d| d.title = "x".repeat(201)), Err(Refusal::TooLong));
    assert_eq!(
        bad(&|d| d.location = "x".repeat(201)),
        Err(Refusal::TooLong)
    );
    assert_eq!(bad(&|d| d.title = "x".repeat(200)), Ok(()));
    assert_eq!(bad(&|d| d.end_ms = d.start_ms), Err(Refusal::Time));
    assert_eq!(bad(&|d| d.end_ms = d.start_ms - 1), Err(Refusal::Time));
    assert_eq!(bad(&|d| d.start_ms = -1), Err(Refusal::Time));
    assert_eq!(bad(&|d| d.end_ms = i64::MAX), Err(Refusal::Time));
    assert_eq!(
        bad(&|d| d.end_ms = d.start_ms + 367 * DAY),
        Err(Refusal::Time)
    );
    // All-day: whole UTC days only.
    assert_eq!(
        bad(&|d| {
            d.all_day = true;
            d.start_ms = NOW - NOW % DAY;
            d.end_ms = d.start_ms + DAY;
        }),
        Ok(())
    );
    assert_eq!(bad(&|d| d.all_day = true), Err(Refusal::Time));
}

#[test]
fn hostile_text_is_refused_or_kept_as_plain_text() {
    // A line break or a control character never gets past the form's check ...
    for t in [
        "x\r\nEND:VEVENT",
        "x\u{2028}y".replace('y', "\u{1}").as_str(),
        "\0",
    ] {
        let mut d = draft();
        d.title = t.into();
        assert_eq!(validate(&d), Err(Refusal::Title), "{t:?}");
    }
    // ... and what is allowed (separators, quotes, markup, other scripts) stays text.
    let mut d = draft();
    d.title = "a,b;c:d\"e\\f <b>g</b> \u{e4}\u{1f600}".into();
    d.location = "\\n; X-EVIL:1".into();
    assert_eq!(validate(&d), Ok(()));
    let e = event_from(&d, &CalendarId("main".into()), None);
    assert_eq!(e.title.as_deref(), Some(d.title.as_str()));
    assert_eq!(e.location.as_deref(), Some(d.location.as_str()));
}

#[test]
fn a_new_event_is_the_persons_own_and_a_changed_one_keeps_its_identity() {
    let cal = CalendarId("main".into());
    let e = event_from(&draft(), &cal, None);
    assert_eq!(e.calendar_id, cal);
    assert!(e.id.0.is_empty() && e.etag.is_none() && e.origin_marker.is_none());
    assert_eq!((e.start_ms, e.end_ms), (at(1), at(2)));
    let base = CalendarEvent {
        id: CalendarEventId("x.ics".into()),
        calendar_id: CalendarId("other".into()),
        etag: Some("\"v1\"".into()),
        organizer: Some("Demo Person".into()),
        online_meeting_url: Some("https://meet.example.invalid/x".into()),
        ..busy("Old", 5, 6)
    };
    let changed = event_from(
        &Draft {
            location: String::new(),
            ..draft()
        },
        &cal,
        Some(&base),
    );
    assert_eq!(changed.id, base.id);
    assert_eq!(
        changed.calendar_id, base.calendar_id,
        "the calendar it is in"
    );
    assert_eq!(changed.etag, base.etag);
    assert_eq!(changed.organizer, base.organizer);
    assert_eq!(changed.title.as_deref(), Some("Planning"));
    assert_eq!(changed.location, None, "an empty place is no place");
}

#[test]
fn only_the_persons_own_whole_appointments_can_be_changed() {
    let ok = CalendarEvent {
        id: CalendarEventId("a.ics".into()),
        etag: Some("\"v1\"".into()),
        ..busy("Mine", 1, 2)
    };
    assert_eq!(editable(&ok), Ok(()));
    let with = |f: &dyn Fn(&mut CalendarEvent)| {
        let mut e = ok.clone();
        f(&mut e);
        editable(&e)
    };
    assert_eq!(
        with(&|e| e.origin_marker = Some("wcb1.a.b".into())),
        Err(Refusal::Mirrored)
    );
    assert_eq!(
        with(&|e| e.id = CalendarEventId("a.ics#123".into())),
        Err(Refusal::Series)
    );
    assert_eq!(with(&|e| e.recurring = true), Err(Refusal::Series));
    assert_eq!(with(&|e| e.title = None), Err(Refusal::Hidden));
    assert_eq!(with(&|e| e.etag = None), Err(Refusal::NoVersion));
    assert_eq!(
        with(&|e| e.etag = Some(String::new())),
        Err(Refusal::NoVersion)
    );
}

fn proposal(token: &str, made_ms: i64) -> Proposal {
    Proposal {
        token: token.into(),
        op: EditOp::Create,
        account: "corp:p1".into(),
        account_label: "Demo".into(),
        abbr: "D".into(),
        color: "#3A6593".into(),
        calendar_name: "Main".into(),
        event: busy("Planning", 1, 2),
        before: None,
        made_ms,
    }
}

#[test]
fn tokens_are_random_hex_and_differ() {
    let a = new_token().unwrap();
    let b = new_token().unwrap();
    assert_eq!(a.len(), 32);
    assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

#[test]
fn only_the_right_token_takes_the_proposal_and_only_once() {
    let mut slot = Some(proposal("abc123", 1_000));
    assert_eq!(
        take_confirmed(&mut slot, "", 1_000).unwrap_err(),
        Refusal::Token
    );
    assert_eq!(
        take_confirmed(&mut slot, "abc124", 1_000).unwrap_err(),
        Refusal::Token
    );
    assert_eq!(
        take_confirmed(&mut slot, "abc12", 1_000).unwrap_err(),
        Refusal::Token
    );
    assert_eq!(
        take_confirmed(&mut slot, "ABC123", 1_000).unwrap_err(),
        Refusal::Token
    );
    assert!(slot.is_some(), "a wrong token leaves it waiting");
    assert_eq!(
        take_confirmed(&mut slot, "abc123", 5_000).unwrap().token,
        "abc123"
    );
    assert!(slot.is_none());
    assert_eq!(
        take_confirmed(&mut slot, "abc123", 5_000).unwrap_err(),
        Refusal::Token
    );
}

#[test]
fn an_old_proposal_expires_and_a_clock_that_went_back_does_not_help() {
    let mut slot = Some(proposal("t", 1_000));
    assert!(take_confirmed(&mut slot.clone(), "t", 1_000 + PROPOSAL_TTL_MS).is_ok());
    assert_eq!(
        take_confirmed(&mut slot, "t", 1_001 + PROPOSAL_TTL_MS).unwrap_err(),
        Refusal::Token
    );
    assert!(slot.is_none(), "an expired one is dropped");
    let mut slot = Some(proposal("t", 10_000));
    assert_eq!(
        take_confirmed(&mut slot, "t", 5_000).unwrap_err(),
        Refusal::Token
    );
}
