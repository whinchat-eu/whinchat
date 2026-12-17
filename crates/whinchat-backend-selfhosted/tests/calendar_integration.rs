// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar against the local Nextcloud test instance
//! (`scripts/talk-instance.sh`; run with `sh scripts/talk-integration.sh`).
//! Ignored by default; without the instance's env file they skip. Synthetic
//! events only, removed again at the end of each test; the instance is on
//! 127.0.0.1 and they trust only its generated CA.

use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

use whinchat_backend_selfhosted::TalkBackend;
use whinchat_backend_selfhosted::test_support::backend;
use whinchat_protocol::{
    AccountId, Backend, BusyStatus, CalendarEvent, CalendarEventId, CalendarId, ErrorKind,
    SecurityPolicy, TimeRange,
};

struct Instance {
    url: String,
    ca_path: String,
    ca: Vec<u8>,
    users: HashMap<String, (String, String)>,
}

fn instance() -> Option<Instance> {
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
    let ca_path = (*vars.get("WHINCHAT_TALK_CA")?).to_string();
    let ca = std::fs::read(&ca_path).ok()?;
    let users = ["alice", "bob"]
        .into_iter()
        .map(|u| {
            let k = u.to_uppercase();
            let user = vars.get(format!("WHINCHAT_TALK_{k}_USER").as_str())?;
            let pw = vars.get(format!("WHINCHAT_TALK_{k}_APP_PASSWORD").as_str())?;
            Some((u.to_string(), ((*user).to_string(), (*pw).to_string())))
        })
        .collect::<Option<_>>()?;
    Some(Instance {
        url: (*vars.get("WHINCHAT_TALK_URL")?).to_string(),
        ca_path,
        ca,
        users,
    })
}

macro_rules! instance {
    () => {
        match instance() {
            Some(i) => i,
            None => return,
        }
    };
}

impl Instance {
    fn login(&self, name: &str) -> (TalkBackend, AccountId) {
        let (user, pw) = &self.users[name];
        let b = backend(
            &format!("cal-{name}"),
            &self.url,
            SecurityPolicy::default(),
            Some(&self.ca),
            Some((user, pw)),
        )
        .unwrap();
        (b, AccountId(user.clone()))
    }

    /// A raw request with curl (the password goes through stdin, not argv).
    fn raw(&self, who: &str, method: &str, path: &str, body: &str) -> (u16, String) {
        let (user, pw) = &self.users[who];
        let mut child = Command::new("curl")
            .args(["-sS", "-K", "-", "--cacert", &self.ca_path, "-X", method])
            .args(["-H", "Content-Type: text/calendar", "-w", "\n%{http_code}"])
            .args(["--data-binary", body])
            .arg(format!("{}{path}", self.url))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("curl");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("user = \"{user}:{pw}\"\n").as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let (body, code) = text.rsplit_once('\n').unwrap_or(("", "0"));
        (code.trim().parse().unwrap_or(0), body.to_string())
    }
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

/// 2031: far from anything else on the instance, and in the future.
fn t(day: i64, hour: i64) -> i64 {
    // 2031-03-01 00:00 UTC
    1_930_089_600_000 + (day * 24 + hour) * 3_600_000
}

fn range() -> TimeRange {
    TimeRange {
        start_ms: t(-1, 0),
        end_ms: t(40, 0),
    }
}

fn event(title: &str, start: i64, end: i64) -> CalendarEvent {
    CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        title: Some(title.into()),
        start_ms: start,
        end_ms: end,
        busy_status: BusyStatus::Busy,
        ..CalendarEvent::default()
    }
}

async fn find(b: &TalkBackend, me: &AccountId, title: &str) -> Vec<CalendarEvent> {
    b.list_events(me, range())
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.title.as_deref() == Some(title))
        .collect()
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn the_calendars_of_a_new_user() {
    let i = instance!();
    let (b, me) = i.login("alice");
    assert!(b.capabilities().calendar_read && b.capabilities().calendar_write);
    let list = b.list_calendars(&me).await.unwrap();
    let personal = list
        .iter()
        .find(|c| c.id.0 == "personal")
        .expect("personal");
    assert!(personal.writable && personal.primary);
    // Newer Nextcloud versions name it in lower case.
    assert_eq!(personal.name.to_lowercase(), "personal");
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn create_read_update_delete_with_etags() {
    let i = instance!();
    let (b, me) = i.login("alice");
    let title = unique("Synthetic meeting");
    let mut ev = event(&title, t(2, 9), t(2, 10));
    ev.location = Some("Room, 42; north".into());
    let made = b.create_event(&me, &ev).await.unwrap();
    assert!(made.id.0.to_ascii_lowercase().ends_with(".ics") && made.etag.is_some());
    // Read back.
    let got = find(&b, &me, &title).await;
    assert_eq!(got.len(), 1);
    let e = &got[0];
    assert_eq!((e.start_ms, e.end_ms), (t(2, 9), t(2, 10)));
    assert_eq!(e.location.as_deref(), Some("Room, 42; north"));
    assert_eq!(e.id, made.id);
    assert_eq!(e.calendar_id, CalendarId("personal".into()));
    // Update with the etag.
    let mut change = e.clone();
    change.start_ms = t(2, 11);
    change.end_ms = t(2, 12);
    change.busy_status = BusyStatus::Free;
    let updated = b.update_event(&me, &change).await.unwrap();
    assert_ne!(updated.etag, e.etag);
    // The old etag is stale now.
    let err = b.update_event(&me, &change).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Conflict);
    let err = b
        .delete_event(&me, &e.calendar_id, &e.id, e.etag.as_deref())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Conflict);
    let got = find(&b, &me, &title).await;
    assert_eq!(
        (got[0].start_ms, got[0].busy_status),
        (t(2, 11), BusyStatus::Free)
    );
    // Delete with the current etag; then it is gone.
    b.delete_event(&me, &got[0].calendar_id, &got[0].id, got[0].etag.as_deref())
        .await
        .unwrap();
    assert!(find(&b, &me, &title).await.is_empty());
    // The event is gone, but the request carries a precondition (`If-Match`): the
    // server answers 412 for it, which means "changed since you read it" and is
    // handled the same way (reload), so a Conflict is the right answer here.
    let err = b
        .delete_event(&me, &got[0].calendar_id, &got[0].id, got[0].etag.as_deref())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Conflict);
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn all_day_events_and_the_free_status() {
    let i = instance!();
    let (b, me) = i.login("alice");
    let title = unique("Synthetic day off");
    let mut ev = event(&title, t(5, 0), t(7, 0));
    ev.all_day = true;
    ev.busy_status = BusyStatus::Free;
    let made = b.create_event(&me, &ev).await.unwrap();
    let got = find(&b, &me, &title).await;
    assert_eq!(got.len(), 1);
    assert!(got[0].all_day && got[0].busy_status == BusyStatus::Free);
    assert_eq!((got[0].start_ms, got[0].end_ms), (t(5, 0), t(7, 0)));
    b.delete_event(&me, &made.calendar_id, &made.id, made.etag.as_deref())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn the_origin_marker_is_stored_and_a_second_create_is_a_conflict() {
    let i = instance!();
    let (b, me) = i.login("alice");
    let marker = format!("wcb1.test{}.{}", std::process::id(), unique("m").len());
    let mut ev = event("Busy", t(10, 9), t(10, 10));
    ev.origin_marker = Some(marker.clone());
    let made = b.create_event(&me, &ev).await.unwrap();
    let err = b.create_event(&me, &ev).await.unwrap_err();
    assert_eq!(
        err.kind(),
        ErrorKind::Conflict,
        "no duplicate of a mirrored event"
    );
    let got: Vec<_> = b
        .list_events(&me, range())
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.origin_marker.as_deref() == Some(marker.as_str()))
        .collect();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].title.as_deref(), Some("Busy"));
    // An update keeps the marker.
    let mut change = got[0].clone();
    change.end_ms = t(10, 11);
    let updated = b.update_event(&me, &change).await.unwrap();
    assert_eq!(updated.origin_marker.as_deref(), Some(marker.as_str()));
    b.delete_event(&me, &made.calendar_id, &made.id, updated.etag.as_deref())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn series_zones_and_cancelled_events_written_by_another_client() {
    let i = instance!();
    let (b, me) = i.login("alice");
    let tag = unique("Synthetic");
    let base = "/remote.php/dav/calendars/alice/personal";
    let series = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VEVENT\r\nUID:{tag}-s\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20310303T100000\r\nDTEND;TZID=Europe/Berlin:20310303T110000\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEXDATE;TZID=Europe/Berlin:20310310T100000\r\nSUMMARY:{tag} series\r\nATTENDEE;CN=Demo:mailto:demo@example.invalid\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let cancelled = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VEVENT\r\nUID:{tag}-c\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20310304T090000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:{tag} cancelled\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let s_path = format!("{base}/{tag}-s.ics").replace(' ', "-");
    let c_path = format!("{base}/{tag}-c.ics").replace(' ', "-");
    assert_eq!(i.raw("alice", "PUT", &s_path, &series).0, 201);
    assert_eq!(i.raw("alice", "PUT", &c_path, &cancelled).0, 201);
    let got = find(&b, &me, &format!("{tag} series")).await;
    // Three weekly events minus the excluded one; 10:00 in Berlin is 09:00 UTC in March (before DST).
    let starts: Vec<_> = got.iter().map(|e| e.start_ms).collect();
    assert_eq!(starts, [t(2, 9), t(16, 9)], "Mar 3 and Mar 17");
    assert!(got[0].id.0.contains('#'));
    assert!(find(&b, &me, &format!("{tag} cancelled")).await.is_empty());
    // One instance of a series cannot be deleted on its own.
    let err = b
        .delete_event(&me, &got[0].calendar_id, &got[0].id, got[0].etag.as_deref())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    // Clean up.
    assert_eq!(i.raw("alice", "DELETE", &s_path, "").0, 204);
    assert_eq!(i.raw("alice", "DELETE", &c_path, "").0, 204);
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn another_user_cannot_touch_the_calendar() {
    let i = instance!();
    let (alice, a) = i.login("alice");
    let (bob, b_me) = i.login("bob");
    let title = unique("Synthetic private");
    let made = alice
        .create_event(&a, &event(&title, t(20, 9), t(20, 10)))
        .await
        .unwrap();
    // Bob sees nothing of it in his own calendar, and cannot delete it by id.
    assert!(find(&bob, &b_me, &title).await.is_empty());
    let err = bob
        .delete_event(&b_me, &made.calendar_id, &made.id, made.etag.as_deref())
        .await
        .unwrap_err();
    // The request carries `If-Match`, and his calendar has no such event: the
    // server answers 412 (a Conflict for us), 404 would do as well. Either way
    // nothing of Alice's was touched, which the next lines check.
    assert!(
        matches!(err.kind(), ErrorKind::NotFound | ErrorKind::Conflict),
        "his own calendar has no such event: {err:?}"
    );
    assert_eq!(find(&alice, &a, &title).await.len(), 1);
    // Straight to Alice's address: refused.
    let path = format!("/remote.php/dav/calendars/alice/personal/{}", made.id.0);
    let (code, _) = i.raw("bob", "DELETE", &path, "");
    assert!(matches!(code, 403 | 404), "{code}");
    assert_eq!(find(&alice, &a, &title).await.len(), 1);
    alice
        .delete_event(&a, &made.calendar_id, &made.id, made.etag.as_deref())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs the local Nextcloud test instance"]
async fn a_wrong_password_is_a_session_error_and_ids_cannot_escape() {
    let i = instance!();
    let (user, _) = i.users["alice"].clone();
    let bad = backend(
        "cal-bad",
        &i.url,
        SecurityPolicy::default(),
        Some(&i.ca),
        Some((&user, "not-the-password")),
    )
    .unwrap();
    let err = bad.list_calendars(&AccountId(user)).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::SessionExpired);
    let (b, me) = i.login("alice");
    let err = b
        .delete_event(
            &me,
            &CalendarId("../bob".into()),
            &CalendarEventId("x.ics".into()),
            Some("\"x\""),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
}
