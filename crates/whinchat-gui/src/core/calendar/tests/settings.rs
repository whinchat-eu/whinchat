use crate::core::backup;
use crate::core::calendar::settings::*;
use crate::core::settings::Settings;
use crate::core::store::{AccountMeta, CalendarPair, MAX_CALENDAR_PAIRS, StoreData};

fn store() -> StoreData {
    let mut s = StoreData::default();
    for p in ["a", "b", "c"] {
        let mut m = AccountMeta::new("corp", p);
        m.label = p.into();
        s.accounts.push(m);
    }
    s
}

#[test]
fn nothing_is_on_until_the_person_says_so() {
    let s = store();
    assert!(s.accounts.iter().all(|a| a.calendar_pairs.is_empty()));
    assert!(pair(&s, "corp:a", "corp:b").is_none());
    assert!(realtime_pairs(&s).is_empty());
    let p = CalendarPair::new("corp:b");
    assert!(!p.busy_block && !p.realtime);
}

#[test]
fn mirroring_and_real_time_are_switched_in_order_and_with_the_warning() {
    let mut s = store();
    // Real time first: refused (no warning, no mirroring).
    assert_eq!(
        set_realtime(&mut s, "corp:a", "corp:b", true, false),
        Err(SettingError::NotWarned)
    );
    assert_eq!(
        set_realtime(&mut s, "corp:a", "corp:b", true, true),
        Err(SettingError::NeedsMirroring)
    );
    assert!(
        pair(&s, "corp:a", "corp:b").is_none() || !pair(&s, "corp:a", "corp:b").unwrap().realtime
    );
    set_busy_block(&mut s, "corp:a", "corp:b", true).unwrap();
    assert!(pair(&s, "corp:a", "corp:b").unwrap().busy_block);
    assert_eq!(
        set_realtime(&mut s, "corp:a", "corp:b", true, false),
        Err(SettingError::NotWarned)
    );
    set_realtime(&mut s, "corp:a", "corp:b", true, true).unwrap();
    assert_eq!(realtime_pairs(&s).len(), 1);
    // The other direction is its own setting.
    assert!(pair(&s, "corp:b", "corp:a").is_none());
    // Switching the mirroring off takes real time with it.
    set_busy_block(&mut s, "corp:a", "corp:b", false).unwrap();
    let p = pair(&s, "corp:a", "corp:b").unwrap();
    assert!(!p.busy_block && !p.realtime);
    // Real time off needs no warning.
    set_busy_block(&mut s, "corp:a", "corp:b", true).unwrap();
    set_realtime(&mut s, "corp:a", "corp:b", true, true).unwrap();
    set_realtime(&mut s, "corp:a", "corp:b", false, false).unwrap();
    assert!(pair(&s, "corp:a", "corp:b").unwrap().busy_block);
}

#[test]
fn bad_pairs_are_refused() {
    let mut s = store();
    assert_eq!(
        set_busy_block(&mut s, "corp:a", "corp:a", true),
        Err(SettingError::SameAccount)
    );
    assert_eq!(
        set_busy_block(&mut s, "corp:a", "corp:zz", true),
        Err(SettingError::UnknownAccount)
    );
    assert_eq!(
        set_busy_block(&mut s, "corp:zz", "corp:a", true),
        Err(SettingError::UnknownAccount)
    );
    s.accounts[1].placeholder = true;
    assert_eq!(
        set_busy_block(&mut s, "corp:a", "corp:b", true),
        Err(SettingError::Placeholder)
    );
    assert_eq!(
        set_busy_block(&mut s, "corp:b", "corp:a", true),
        Err(SettingError::Placeholder)
    );
    s.accounts[1].placeholder = false;
    for i in 0..MAX_CALENDAR_PAIRS {
        s.accounts[0]
            .calendar_pairs
            .push(CalendarPair::new(&format!("t{i}")));
    }
    assert_eq!(
        set_busy_block(&mut s, "corp:a", "corp:b", true),
        Err(SettingError::TooMany)
    );
}

#[test]
fn removing_an_account_removes_its_pairs() {
    let mut s = store();
    set_busy_block(&mut s, "corp:a", "corp:b", true).unwrap();
    set_busy_block(&mut s, "corp:b", "corp:c", true).unwrap();
    set_busy_block(&mut s, "corp:c", "corp:a", true).unwrap();
    forget_account(&mut s, "corp:b");
    assert!(pair(&s, "corp:a", "corp:b").is_none());
    assert!(pair(&s, "corp:b", "corp:c").is_none());
    assert!(pair(&s, "corp:c", "corp:a").is_some());
}

#[test]
fn the_settings_export_never_carries_the_mirroring_and_an_import_leaves_it_off() {
    let mut s = store();
    set_busy_block(&mut s, "corp:a", "corp:b", true).unwrap();
    set_realtime(&mut s, "corp:a", "corp:b", true, true).unwrap();
    let text = backup::export(&Settings::defaults(Some("en")), &s);
    let lower = text.to_lowercase();
    for word in ["calendar", "busyblock", "realtime", "mirror"] {
        assert!(!lower.contains(word), "{word} in the export");
    }
    // What an import brings in has the careful defaults.
    let parsed = backup::parse(&text, Some("en")).unwrap();
    assert!(
        parsed
            .accounts
            .iter()
            .all(|a| a.meta.calendar_pairs.is_empty())
    );
    // A file that tries to switch it on is not read as such.
    let tricked = text.replace(
        "\"accounts\": [",
        "\"accounts\": [{\"ref\":\"x\",\"backend\":\"corp\",\"calendarPairs\":[{\"target\":\"corp:b\",\"busyBlock\":true,\"realtime\":true}]},",
    );
    if let Ok(p) = backup::parse(&tricked, Some("en")) {
        assert!(p.accounts.iter().all(|a| a.meta.calendar_pairs.is_empty()));
    }
}

#[test]
fn the_warning_texts_exist_in_every_language() {
    for lang in ["en", "de", "fr"] {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("locales")
            .join(lang);
        let text = std::fs::read_to_string(dir.join("gui.ftl")).unwrap();
        for key in [
            REALTIME_WARNING_KEY,
            MIRROR_NOTICE_KEY,
            "feature-calendar-sync",
        ] {
            assert!(
                text.lines().any(|l| l.starts_with(&format!("{key} = "))),
                "{lang}: {key}"
            );
        }
    }
    assert!(REALTIME_WARNING.contains("Busy") && REALTIME_WARNING.contains("other service"));
}
