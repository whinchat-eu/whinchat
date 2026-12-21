//! The update check with a mock provider: no test reaches the network.

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::core::update::{FetchError, ReleaseProvider, UPDATE_REPO};

type Answer = std::result::Result<String, FetchError>;

pub(super) struct Mock {
    answers: Mutex<Vec<Answer>>,
    calls: AtomicUsize,
    repos: Mutex<Vec<String>>,
}

impl Mock {
    pub(super) fn new(answers: Vec<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers),
            calls: AtomicUsize::new(0),
            repos: Mutex::new(Vec::new()),
        })
    }
    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ReleaseProvider for Mock {
    fn releases(&self, repo: &str) -> BoxFuture<'_, Answer> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.repos.lock().unwrap().push(repo.to_string());
        let mut a = self.answers.lock().unwrap();
        let next = if a.len() > 1 {
            a.remove(0)
        } else {
            a[0].clone()
        };
        Box::pin(async move { next })
    }
}

fn releases(tags: &[(&str, bool)]) -> String {
    let list: Vec<_> = tags
        .iter()
        .map(|(t, pre)| {
            serde_json::json!({"tag_name": t, "prerelease": pre, "draft": false,
                "html_url": format!("https://github.com/{UPDATE_REPO}/releases/tag/{t}")})
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

fn start_updates(name: &str, mock: &Arc<Mock>, version: &str) -> Harness {
    start_in(temp_dir(name), &FakeFactory::new(&[]), |c, _| {
        c.release_provider = Some(mock.clone() as Arc<dyn ReleaseProvider>);
        c.app_version = Some(version.into());
    })
}

#[tokio::test]
async fn the_check_is_off_by_default_and_asks_nothing() {
    let mock = Mock::new(vec![Ok(releases(&[("v9.0.0", false)]))]);
    let h = start_updates("upd-off", &mock, "0.1.0");
    h.idle().await;
    let s = h.core.snapshot();
    assert!(!s.check_updates && s.update_version.is_empty() && s.update_url.is_empty());
    // Other work does not wake it either.
    h.send(Command::SetTheme("dark".into()));
    h.idle().await;
    assert_eq!(mock.calls(), 0);
    assert!(h.core.traffic_rows().is_empty());
}

#[tokio::test]
async fn switching_it_on_asks_once_shows_the_notice_and_logs_the_request() {
    let mock = Mock::new(vec![Ok(releases(&[
        ("v0.3.0", false),
        ("v0.2.0", false),
        ("v0.1.0", false),
    ]))]);
    let h = start_updates("upd-on", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    let s = h.until("notice", |s| !s.update_version.is_empty()).await;
    assert_eq!(s.update_version, "0.3.0");
    assert_eq!(
        s.update_url,
        format!("https://github.com/{UPDATE_REPO}/releases/tag/v0.3.0")
    );
    assert!(s.check_updates);
    assert_eq!(mock.calls(), 1);
    assert_eq!(mock.repos.lock().unwrap()[0], UPDATE_REPO);
    // The connection log says what, where to and which kind of data.
    until_ok("traffic", || !h.core.traffic_rows().is_empty()).await;
    let row = h.core.traffic_rows().remove(0);
    assert_eq!(
        (
            row.host.as_str(),
            row.feature.as_str(),
            row.category.as_str(),
            row.account_id.as_str()
        ),
        ("api.github.com", "updates", "metadata", "")
    );
    // Off and on again within a day: no second request.
    h.send(Command::SetCheckUpdates(false));
    let s = h.until("off", |s| !s.check_updates).await;
    assert!(s.update_version.is_empty(), "no notice while it is off");
    h.send(Command::SetCheckUpdates(true));
    h.until("on", |s| s.check_updates).await;
    h.idle().await;
    assert_eq!(mock.calls(), 1);
    // The same through the data sheet row of the privacy page.
    h.send(Command::LoadDataSheet("app".into()));
    h.until("sheet", |s| s.data_sheet_account == "app").await;
    let rows: Vec<_> = h
        .core
        .sheet_rows()
        .into_iter()
        .filter(|r| r.feature == "updates")
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].hosts.as_str(), "api.github.com");
    assert!(rows[0].optional && rows[0].third_party && rows[0].enabled);
    h.send(Command::SetFeatureEnabled {
        account: "app".into(),
        feature: "updates".into(),
        enabled: false,
    });
    h.until("off by sheet", |s| !s.check_updates).await;
    assert!(
        h.core
            .sheet_rows()
            .iter()
            .any(|r| r.feature == "updates" && !r.enabled)
    );
}

#[tokio::test]
async fn the_last_request_and_the_notice_survive_a_restart_without_asking_again() {
    let mock = Mock::new(vec![Ok(releases(&[("v0.2.0", false)]))]);
    let h = start_updates("upd-restart", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    h.until("notice", |s| s.update_version == "0.2.0").await;
    let state = h.dir.join("update-state.json");
    // Ending the program writes the state; no queued write comes after it.
    h.core.shutdown();
    assert_eq!(read_json(&state)["version"], "0.2.0");
    assert!(read_json(&state)["lastCheckMs"].as_i64().unwrap() > 0);
    let mock2 = Mock::new(vec![Ok(releases(&[("v0.9.0", false)]))]);
    let h2 = start_in(h.dir.clone(), &FakeFactory::new(&[]), |c, _| {
        c.release_provider = Some(mock2.clone() as Arc<dyn ReleaseProvider>);
        c.app_version = Some("0.1.0".into());
    });
    let s = h2.until("loaded", |s| s.check_updates).await;
    assert_eq!(s.update_version, "0.2.0");
    h2.idle().await;
    assert_eq!(mock2.calls(), 0, "a day has not passed");
    // A request that is a day old is made again at the start.
    let mut stored = read_json(&state);
    stored["lastCheckMs"] = serde_json::json!(1);
    std::fs::write(&state, stored.to_string()).unwrap();
    let mock3 = Mock::new(vec![Ok(releases(&[("v0.9.0", false)]))]);
    let h3 = start_in(h.dir.clone(), &FakeFactory::new(&[]), |c, _| {
        c.release_provider = Some(mock3.clone() as Arc<dyn ReleaseProvider>);
        c.app_version = Some("0.1.0".into());
    });
    h3.until("asked", |s| s.update_version == "0.9.0").await;
    assert_eq!(mock3.calls(), 1);
}

#[tokio::test]
async fn ending_the_program_writes_the_state_and_no_queued_write_follows() {
    let mock = Mock::new(vec![Ok(releases(&[("v0.2.0", false)]))]);
    let h = start_updates("upd-shutdown", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    h.until("notice", |s| s.update_version == "0.2.0").await;
    h.core.shutdown();
    let state = h.dir.join("update-state.json");
    assert_eq!(read_json(&state)["version"], "0.2.0");
    // The writes the check queued find nothing new to write, whenever they run.
    std::fs::write(&state, "{}").unwrap();
    for _ in 0..50 {
        tokio::task::spawn_blocking(|| ()).await.unwrap();
    }
    h.core.shutdown();
    assert_eq!(read_json(&state), serde_json::json!({}));
}

#[tokio::test]
async fn a_missing_repository_is_no_update_and_a_failure_is_quiet() {
    let mock = Mock::new(vec![Err(FetchError::NotFound)]);
    let h = start_updates("upd-404", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    until_ok("asked", || mock.calls() == 1).await;
    h.idle().await;
    let s = h.core.snapshot();
    assert!(s.update_version.is_empty() && s.error_text.is_empty());
    // A failure shows no error and no notice either.
    let mock = Mock::new(vec![Err(FetchError::Failed)]);
    let h = start_updates("upd-fail", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    until_ok("asked", || mock.calls() == 1).await;
    h.idle().await;
    let s = h.core.snapshot();
    assert!(s.update_version.is_empty() && s.error_text.is_empty());
    assert!(s.check_updates);
    // The failed attempt counts for the day.
    until_ok("counted", || {
        read_json(&h.dir.join("update-state.json"))["lastCheckMs"]
            .as_i64()
            .unwrap_or(0)
            > 0
    })
    .await;
}

#[tokio::test]
async fn pre_releases_compare_below_the_release_and_nothing_newer_means_no_notice() {
    let mock = Mock::new(vec![Ok(releases(&[("v0.1.0", false)]))]);
    let h = start_updates("upd-pre", &mock, "0.1.0-alpha.1");
    h.send(Command::SetCheckUpdates(true));
    let s = h.until("notice", |s| !s.update_version.is_empty()).await;
    assert_eq!(s.update_version, "0.1.0");
    let mock = Mock::new(vec![Ok(releases(&[("v0.1.0", false), ("v0.0.9", false)]))]);
    let h = start_updates("upd-same", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    until_ok("asked", || mock.calls() == 1).await;
    h.idle().await;
    assert!(h.core.snapshot().update_version.is_empty());
}

#[tokio::test]
async fn dismissing_hides_the_notice_for_that_version_only() {
    let mock = Mock::new(vec![Ok(releases(&[("v0.2.0", false)]))]);
    let h = start_updates("upd-dismiss", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    h.until("notice", |s| s.update_version == "0.2.0").await;
    h.send(Command::DismissUpdate);
    h.until("hidden", |s| s.update_version.is_empty()).await;
    assert!(h.core.snapshot().check_updates);
    until_ok("stored", || {
        read_json(&h.dir.join("update-state.json"))["dismissed"] == "0.2.0"
    })
    .await;
}

#[tokio::test]
async fn without_a_provider_nothing_is_asked_even_when_it_is_on() {
    let h = start("upd-noprovider", &FakeFactory::new(&[]));
    h.send(Command::SetCheckUpdates(true));
    h.until("on", |s| s.check_updates).await;
    h.idle().await;
    assert!(h.core.snapshot().update_version.is_empty());
    assert!(h.core.traffic_rows().is_empty());
}

#[tokio::test]
async fn deleting_all_local_data_switches_the_check_off_and_removes_its_files() {
    let mock = Mock::new(vec![Ok(releases(&[("v0.2.0", false)]))]);
    let h = start_updates("upd-wipe", &mock, "0.1.0");
    h.send(Command::SetCheckUpdates(true));
    h.until("notice", |s| s.update_version == "0.2.0").await;
    until_ok("file", || h.dir.join("update-state.json").exists()).await;
    h.send(Command::DeleteAllLocalData);
    h.until("wiped", |s| !s.check_updates).await;
    until_ok("gone", || !h.dir.join("update-state.json").exists()).await;
    // The state is forgotten, not only hidden: ending the program writes nothing.
    h.core.shutdown();
    assert!(!h.dir.join("update-state.json").exists());
}
