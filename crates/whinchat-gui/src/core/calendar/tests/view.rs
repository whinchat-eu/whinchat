use super::*;
use crate::core::calendar::agenda::{AgendaAccount, AgendaItem, scope_in};
use crate::core::calendar::conflicts::{ConflictSettings, detect};
use crate::core::calendar::view::*;
use serde_json::Value;
use whinchat_protocol::{CalendarEventId, ErrorKind};

fn account(key: &str) -> AgendaAccount {
    AgendaAccount {
        key: key.into(),
        label: format!("Label {key}"),
        abbr: "AB".into(),
        color: "#112233".into(),
    }
}

fn item(acct: &str, id: &str, title: Option<&str>, from: i64, to: i64) -> AgendaItem {
    let a = account(acct);
    AgendaItem {
        account: a.key,
        abbr: a.abbr,
        color: a.color,
        event: whinchat_protocol::CalendarEvent {
            id: CalendarEventId(id.into()),
            title: title.map(Into::into),
            ..busy("x", from, to)
        },
    }
}

#[test]
fn the_permission_is_found_in_an_error_text() {
    assert_eq!(
        scope_in("The permission Calendars.Read is missing."),
        Some("Calendars.Read".into())
    );
    assert_eq!(
        scope_in("needs Calendars.ReadWrite."),
        Some("Calendars.ReadWrite".into())
    );
    assert_eq!(scope_in("nothing named"), None);
}

#[test]
fn the_agenda_json_marks_overlaps_between_accounts_and_keeps_hidden_titles_empty() {
    let items = vec![
        item("a", "1", Some("Review"), 1, 3),
        item("b", "2", None, 2, 4),
        item("a", "3", Some("Alone"), 10, 11),
        item("a", "4", Some("Same account"), 2, 3),
    ];
    let groups = detect(&items, &ConflictSettings::default());
    let accounts = vec![
        AccountView {
            account: account("a"),
            state: AccountState::Ok,
        },
        AccountView {
            account: account("b"),
            state: AccountState::Denied {
                scope: Some("Calendars.Read".into()),
            },
        },
    ];
    let json = agenda_json(window(), &accounts, &items, &groups, false);
    let v: Value = serde_json::from_str(&json).unwrap();
    let e = v["events"].as_array().unwrap();
    assert_eq!(e.len(), 4);
    assert_eq!(e[1]["title"], "");
    assert_eq!(e[0]["conflict"], e[1]["conflict"]);
    assert_eq!(e[2]["conflict"], -1);
    assert_eq!(e[0]["conflictWith"][0], "Label b");
    assert_eq!(v["accounts"][1]["status"], "denied");
    assert_eq!(v["accounts"][1]["scope"], "Calendars.Read");
    assert_eq!(v["conflicts"].as_array().unwrap().len(), 1);
}

#[test]
fn failures_get_a_name_the_interface_has_a_text_for() {
    for k in [
        ErrorKind::Network,
        ErrorKind::RateLimited,
        ErrorKind::NotSignedIn,
        ErrorKind::Service,
    ] {
        assert!(!kind_name(k).is_empty());
    }
}
