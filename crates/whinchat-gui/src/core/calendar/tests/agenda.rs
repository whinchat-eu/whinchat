use std::sync::Arc;

use super::*;
use crate::core::calendar::access::CalendarAccess;
use crate::core::calendar::agenda::*;
use crate::core::calendar::fake::Fake;
use whinchat_protocol::ErrorKind;

fn acct(key: &str, abbr: &str, color: &str) -> AgendaAccount {
    AgendaAccount {
        key: key.into(),
        label: key.into(),
        abbr: abbr.into(),
        color: color.into(),
    }
}

type Accounts = Vec<(AgendaAccount, Arc<dyn CalendarAccess>)>;

fn pair() -> (Arc<Fake>, Arc<Fake>, Accounts) {
    let (a, b) = (Arc::new(Fake::new()), Arc::new(Fake::new()));
    let list: Vec<(AgendaAccount, Arc<dyn CalendarAccess>)> = vec![
        (acct("corp:a", "WK", "#2563eb"), a.clone()),
        (acct("talk:b", "PV", "#16a34a"), b.clone()),
    ];
    (a, b, list)
}

fn names(accts: &[(AgendaAccount, Arc<dyn CalendarAccess>)]) -> Vec<AgendaAccount> {
    accts.iter().map(|(a, _)| a.clone()).collect()
}

#[tokio::test]
async fn the_agenda_merges_accounts_in_time_order_with_colours() {
    let (a, b, list) = pair();
    a.add("late", 5, 6);
    a.add("early", 1, 2);
    b.add("middle", 3, 4);
    b.add("outside", 24 * 40, 24 * 40 + 1);
    let mut cache = AgendaCache::default();
    let report = cache.refresh(&list, window(), NOW, false).await;
    assert!(report.iter().all(|(_, o)| *o == Outcome::Fetched));
    let items = cache.query(&names(&list), window());
    let got: Vec<_> = items
        .iter()
        .map(|i| {
            (
                i.event.title.as_deref().unwrap(),
                i.abbr.as_str(),
                i.color.as_str(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("early", "WK", "#2563eb"),
            ("middle", "PV", "#16a34a"),
            ("late", "WK", "#2563eb")
        ]
    );
    // A narrower query is served from the same entry.
    let narrow = TimeRange {
        start_ms: at(2),
        end_ms: at(4),
    };
    assert_eq!(cache.query(&names(&list), narrow).len(), 1);
}

#[tokio::test]
async fn a_fresh_cache_is_not_fetched_again_until_the_ttl_or_a_force() {
    let (a, _b, list) = pair();
    a.add("x", 1, 2);
    let mut cache = AgendaCache::default();
    cache.refresh(&list, window(), NOW, false).await;
    assert_eq!(a.counts().0, 1);
    let r = cache.refresh(&list, window(), NOW + 60_000, false).await;
    assert!(r.iter().all(|(_, o)| *o == Outcome::Cached));
    assert_eq!(a.counts().0, 1);
    // Past the time to live.
    let r = cache.refresh(&list, window(), NOW + 301_000, false).await;
    assert!(r.iter().all(|(_, o)| *o == Outcome::Fetched));
    assert_eq!(a.counts().0, 2);
    // Forced, but inside the minimum gap: waits. Later: fetches.
    let t = NOW + 301_000;
    let r = cache.refresh(&list, window(), t + 5_000, true).await;
    assert!(r.iter().all(|(_, o)| *o == Outcome::Waiting));
    let r = cache.refresh(&list, window(), t + 16_000, true).await;
    assert!(r.iter().all(|(_, o)| *o == Outcome::Fetched));
    assert!(!cache.is_stale("corp:a", window(), t + 17_000));
    assert!(cache.is_stale("corp:a", window(), t + 17_000 + 301_000));
}

#[tokio::test]
async fn a_wider_range_than_cached_is_fetched() {
    let (a, _b, list) = pair();
    let mut cache = AgendaCache::default();
    let small = TimeRange {
        start_ms: at(0),
        end_ms: at(48),
    };
    cache.refresh(&list, small, NOW, false).await;
    assert!(cache.is_stale("corp:a", window(), NOW + 1));
    let r = cache.refresh(&list, window(), NOW + 20_000, false).await;
    assert!(r.iter().all(|(_, o)| *o == Outcome::Fetched));
    assert_eq!(a.counts().0, 2);
}

#[tokio::test]
async fn a_failing_account_backs_off_and_keeps_its_old_events() {
    let (a, b, list) = pair();
    a.add("kept", 1, 2);
    b.add("other", 2, 3);
    let mut cache = AgendaCache::default();
    cache.refresh(&list, window(), NOW, false).await;
    // Later the first account fails.
    a.script_lists(&[
        Some(ErrorKind::Network),
        Some(ErrorKind::Network),
        Some(ErrorKind::Network),
    ]);
    let mut t = NOW + 400_000;
    let r = cache.refresh(&list, window(), t, false).await;
    assert!(r.contains(&("corp:a".into(), Outcome::Failed(ErrorKind::Network))));
    assert!(r.contains(&("talk:b".into(), Outcome::Fetched)));
    assert_eq!(cache.last_error("corp:a"), Some(ErrorKind::Network));
    assert!(cache.is_stale("corp:a", window(), t));
    // The earlier events stay in the agenda.
    assert_eq!(cache.query(&names(&list), window()).len(), 2);
    // Waits one minute, then two, then four.
    for wait_s in [60, 120, 240] {
        let r = cache
            .refresh(&list, window(), t + wait_s * 1000 - 1, false)
            .await;
        assert!(r.contains(&("corp:a".into(), Outcome::Waiting)), "{wait_s}");
        t += wait_s * 1000;
        let r = cache.refresh(&list, window(), t, false).await;
        if wait_s < 240 {
            assert!(
                r.contains(&("corp:a".into(), Outcome::Failed(ErrorKind::Network))),
                "{wait_s}"
            );
        } else {
            assert!(r.contains(&("corp:a".into(), Outcome::Fetched)));
        }
    }
    // Recovered: no error, no longer stale.
    assert_eq!(cache.last_error("corp:a"), None);
}

#[tokio::test]
async fn the_back_off_is_capped() {
    let (a, _b, list) = pair();
    a.script_lists(&[Some(ErrorKind::Network); 30]);
    let mut cache = AgendaCache::default();
    let mut t = NOW;
    for _ in 0..12 {
        cache.refresh(&list, window(), t, false).await;
        t += 15 * 60_000;
    }
    // After many failures the wait is 15 minutes, not more.
    let r = cache.refresh(&list, window(), t - 1, false).await;
    assert!(r.contains(&("corp:a".into(), Outcome::Waiting)));
    let r = cache.refresh(&list, window(), t, false).await;
    assert!(matches!(
        r.iter().find(|(k, _)| k == "corp:a").unwrap().1,
        Outcome::Failed(_) | Outcome::Fetched
    ));
}

#[tokio::test]
async fn invalidate_and_forget() {
    let (a, b, list) = pair();
    a.add("x", 1, 2);
    b.add("y", 1, 2);
    let mut cache = AgendaCache::default();
    cache.refresh(&list, window(), NOW, false).await;
    a.add("new", 3, 4);
    cache.invalidate("corp:a");
    assert!(cache.is_stale("corp:a", window(), NOW + 1));
    assert!(!cache.is_stale("talk:b", window(), NOW + 1));
    cache.refresh(&list, window(), NOW + 20_000, false).await;
    assert_eq!(cache.query(&names(&list), window()).len(), 3);
    // A signed-out account is gone from the agenda at once.
    cache.forget("talk:b");
    assert_eq!(cache.query(&names(&list), window()).len(), 2);
    assert!(cache.is_stale("talk:b", window(), NOW));
    let only_a = vec![acct("corp:a", "WK", "#2563eb")];
    assert_eq!(cache.query(&only_a, window()).len(), 2);
    cache.clear();
    assert!(cache.query(&names(&list), window()).is_empty());
}

#[tokio::test]
async fn accounts_without_a_calendar_are_skipped() {
    let (a, _b, list) = pair();
    a.cannot_read(true);
    a.add("hidden", 1, 2);
    let mut cache = AgendaCache::default();
    let r = cache.refresh(&list, window(), NOW, false).await;
    assert!(r.contains(&("corp:a".into(), Outcome::NoCalendar)));
    assert_eq!(a.counts().0, 0, "not even asked");
    assert!(cache.query(&names(&list), window()).is_empty());
}

#[test]
fn the_agenda_cache_never_touches_the_disk() {
    // The cache lives in memory only: the module does not use the file system.
    let src = include_str!("../agenda.rs");
    assert!(!src.contains("std::fs") && !src.contains("fsutil") && !src.contains("File::"));
}
