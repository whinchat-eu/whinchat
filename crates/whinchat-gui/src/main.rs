//! Whinchat, the Qt Quick front end.

mod bridge;
mod core;
mod corp;

use std::path::PathBuf;
use std::sync::Arc;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
use whinchat_protocol::BackendFactory;

use crate::core::demo::DemoFactory;
use crate::core::options::Options;
use crate::core::{CoreConfig, LocalPaths};

/// The real backends. A further backend is one more line here.
fn registry() -> Vec<Arc<dyn BackendFactory>> {
    vec![Arc::new(corp::CorpFactory)]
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
    match &options.settings {
        // Another settings file: its directory is the only place Whinchat
        // writes to and deletes from.
        Some(path) => LocalPaths::beside(path.clone(), Vec::new()),
        None => LocalPaths::standard(&|name| std::env::var(name).ok()),
    }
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
