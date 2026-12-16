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
    let mut paths = match &options.settings {
        // Another settings file: its directory is the only place Whinchat
        // writes to and deletes from.
        Some(path) => LocalPaths::beside(path.clone(), Vec::new()),
        None => LocalPaths::standard(&|name| std::env::var(name).ok()),
    };
    paths.profile_dir = Some(profile_dir());
    paths
}

fn main() {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("whinchat: {e}");
            eprintln!(
                "usage: whinchat [--demo] [--lang en|de] [--theme system|light|dark] [--settings <file>]\n       [--screenshot <png> [--open <n>] [--area <n>] [--account <n>] [--view <name>]\n        [--size <w>x<h>] [--delay <ms>] [--sign-in personal|work]]"
            );
            std::process::exit(2);
        }
    };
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
            initial_store,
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
                "area": options.area, "account": options.account,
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
    fn both_backends_are_registered() {
        let ids: Vec<_> = registry().iter().map(|f| f.id()).collect();
        assert_eq!(ids, ["corp", "talk"]);
    }
}
