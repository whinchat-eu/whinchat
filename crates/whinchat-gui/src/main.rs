//! Whinchat, the Qt Quick front end.

mod bridge;
mod core;

use std::path::PathBuf;
use std::sync::Arc;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
use whinchat_backend_corp::CorpFactory;
use whinchat_backend_selfhosted::TalkFactory;
use whinchat_protocol::BackendFactory;

use crate::core::demo::DemoFactory;
use crate::core::notify::{Clock, NotificationSink, RecordingSink, SystemClock};
use crate::core::options::Options;
use crate::core::{CoreConfig, LocalPaths};

/// The real backends. A further backend is one more line here.
fn registry() -> Vec<Arc<dyn BackendFactory>> {
    vec![Arc::new(CorpFactory), Arc::new(TalkFactory::new())]
}

/// Where each backend keeps what is stored for a profile, for
/// `deleteAllLocalData`: the config folder of a corporate profile, the
/// profile file of a Talk profile. The first account's profile (`""`) is the
/// backend's own config folder: signing out empties it, nothing removes it.
fn profile_dir() -> core::ProfileDir {
    let talk = TalkFactory::new();
    Arc::new(move |backend, profile| match backend {
        "corp" if !profile.is_empty() => whinchat_backend_corp::config::profile_dir(profile).ok(),
        "talk" => talk.profile_file(profile),
        _ => None,
    })
}

/// Seconds the local time is ahead of UTC, as Qt knows it.
fn local_offset() -> i32 {
    cxx_qt_lib::QDateTime::current_date_time().offset_from_utc()
}

/// Where notifications go: the desktop, or in the demo a list that the settings page shows.
fn notification_sink(demo: bool, rt: &tokio::runtime::Handle) -> Arc<dyn NotificationSink> {
    if demo {
        return Arc::new(RecordingSink::default());
    }
    #[cfg(target_os = "linux")]
    return Arc::new(core::desktop::DbusSink::start(rt));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = rt;
        Arc::new(crate::core::notify::NullSink)
    }
}

/// The private directory of the tray icon with the unread number: the runtime directory.
fn tray_dir(demo: bool) -> Option<PathBuf> {
    let base = std::env::var("XDG_RUNTIME_DIR").ok()?;
    (!demo && std::path::Path::new(&base).is_absolute())
        .then(|| PathBuf::from(base).join("whinchat"))
}

fn local_paths(options: &Options) -> LocalPaths {
    if options.demo {
        // Nothing of a demo run is stored; a settings file only on request.
        return LocalPaths {
            settings: options.settings.clone(),
            roots: options
                .settings
                .iter()
                .filter_map(|p| p.parent().map(PathBuf::from))
                .collect(),
            ..LocalPaths::default()
        };
    }
    let env = |name: &str| std::env::var(name).ok();
    let mut paths = match &options.settings {
        // Another settings file: its directory is the only place Whinchat
        // writes to and deletes from; `isolate_environment` moved the
        // backends there too.
        Some(path) => LocalPaths::beside(path.clone(), Vec::new()).with_app_dirs(&env),
        None => LocalPaths::standard(&env),
    };
    paths.profile_dir = Some(profile_dir());
    paths
}

/// The XDG variables for a run with its own settings file: the config, data,
/// cache and state directories of everything Whinchat does lie beside that
/// file, so the profiles and sign-ins of a normal run are neither read nor
/// deleted.
fn isolated_environment(settings: &std::path::Path) -> Vec<(&'static str, PathBuf)> {
    let dir = settings
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
    ]
    .map(|(name, sub)| (name, dir.join("xdg").join(sub)))
    .into()
}

fn main() {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("whinchat: {e}");
            eprintln!(
                "usage: whinchat [--demo] [--lang en|de|fr] [--theme <name>] [--accent <#rrggbb>]\n       [--font-scale <80-200>] [--compact] [--settings <file>]\n       [--screenshot <png> [--open <n>] [--area <n>] [--account <n>] [--view <name>] [--split <n>]\n        [--size <w>x<h>] [--delay <ms>] [--sign-in personal|work]]"
            );
            std::process::exit(2);
        }
    };
    if !options.demo
        && let Some(settings) = &options.settings
    {
        for (name, path) in isolated_environment(settings) {
            // SAFETY: nothing else runs yet (no runtime, no Qt, no other thread).
            unsafe { std::env::set_var(name, path) };
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("WHINCHAT_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(whinchat_backend_corp::redact::Scrubbed(std::io::stderr))
        .init();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the async runtime starts");
    let (factories, initial_store): (Vec<Arc<dyn BackendFactory>>, _) = if options.demo {
        (vec![Arc::new(DemoFactory)], Some(DemoFactory::seed()))
    } else {
        (registry(), None)
    };
    let core = core::Core::start(
        rt.handle(),
        CoreConfig {
            factories,
            paths: local_paths(&options),
            language_override: options.language,
            theme_override: options.theme,
            accent_override: options.accent,
            font_scale_override: options.font_scale,
            compact_override: options.compact.then_some(true),
            split_override: options.split.map(|_| true),
            initial_store,
            // The demo never asks; a real run asks only after the person switched it on.
            release_provider: (!options.demo)
                .then(|| Arc::new(core::update::Github) as Arc<dyn core::update::ReleaseProvider>),
            app_version: None,
            notify_sink: Some(notification_sink(options.demo, rt.handle())),
            clock: Some(Arc::new(SystemClock {
                offset: local_offset,
            }) as Arc<dyn Clock>),
            tray_dir: tray_dir(options.demo),
        },
        Arc::new(bridge::notify_change),
    );
    bridge::install_core(core);
    if let Some(path) = &options.screenshot {
        let (width, height) = options.size.unwrap_or((1040, 680));
        bridge::app::install_screenshot(
            serde_json::json!({
                "path": path, "open": options.open, "width": width, "height": height,
                "delay": options.delay.unwrap_or(1500),
                "signIn": options.sign_in,
                "area": options.area, "account": options.account, "split": options.split,
                "view": options.view.unwrap_or_default(),
            })
            .to_string(),
        );
    }

    bridge::app::init_web_view();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/eu/whinchat/app/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        std::process::exit(app.exec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_folders_are_the_backends_own_and_never_the_first_accounts() {
        let dir = profile_dir();
        assert!(dir("corp", "").is_none());
        assert!(dir("corp", "../x").is_none());
        assert!(dir("corp", "acct-1").is_some_and(|p| p.ends_with("profiles/acct-1")));
        assert!(dir("talk", "acct-1").is_some_and(|p| p.ends_with("talk/acct-1.json")));
        assert!(dir("talk", "../x").is_none() && dir("talk", "").is_none());
        assert!(dir("other", "acct-1").is_none());
    }

    #[test]
    fn a_run_with_its_own_settings_file_keeps_everything_beside_it() {
        let env = isolated_environment(std::path::Path::new("/t/run/gui.json"));
        assert_eq!(env.len(), 4);
        assert!(env.iter().all(|(_, p)| p.starts_with("/t/run/xdg")));
        let var = |name: &str| {
            env.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, p)| p.to_string_lossy().into_owned())
        };
        let paths = LocalPaths::beside("/t/run/gui.json".into(), Vec::new()).with_app_dirs(&var);
        assert!(
            paths.roots.iter().all(|r| r.starts_with("/t/run")),
            "{:?}",
            paths.roots
        );
        assert_eq!(
            paths.contents,
            ["/t/run/xdg/cache/whinchat"].map(PathBuf::from)
        );
    }

    #[test]
    fn both_backends_are_registered() {
        let ids: Vec<_> = registry().iter().map(|f| f.id()).collect();
        assert_eq!(ids, ["corp", "talk"]);
    }
}
