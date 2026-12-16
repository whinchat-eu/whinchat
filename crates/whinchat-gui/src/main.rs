//! Whinchat, the Qt Quick front end.

mod bridge;
mod core;

use std::sync::Arc;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
use whinchat_backend_corp::CorpBackend;
use whinchat_protocol::{AccountKind, Backend};

use crate::core::demo::DemoBackend;
use crate::core::options::Options;

fn main() {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("whinchat: {e}");
            eprintln!(
                "usage: whinchat [--demo] [--lang en|de] [--theme system|light|dark] [--settings <file>]\n       [--screenshot <png> [--open <n>] [--size <w>x<h>] [--delay <ms>] [--sign-in personal|work]]"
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
    let backends: Vec<Arc<dyn Backend>> = if options.demo {
        vec![
            Arc::new(DemoBackend::new("demo-a", "Demo Alpha", AccountKind::Work)),
            Arc::new(DemoBackend::new(
                "demo-b",
                "Demo Beta",
                AccountKind::Personal,
            )),
        ]
    } else {
        vec![Arc::new(CorpBackend::new())]
    };
    let core = core::Core::start(
        rt.handle(),
        backends,
        core::SettingsStore {
            path: options.settings,
            language_override: options.language,
            theme_override: options.theme,
        },
        Arc::new(bridge::app::notify_change),
    );
    bridge::app::install_core(core);
    if let Some(path) = &options.screenshot {
        let (width, height) = options.size.unwrap_or((1040, 680));
        bridge::app::install_screenshot(
            serde_json::json!({
                "path": path, "open": options.open, "width": width, "height": height,
                "delay": options.delay.unwrap_or(1500),
                "signIn": options.sign_in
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
