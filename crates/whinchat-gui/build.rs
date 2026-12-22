//! Builds the cxx-qt bridge and registers every file under `qml/` in the QML
//! module `eu.whinchat.app` (`.qml`) and in the resource system (svg, fonts).

use cxx_qt_build::{CxxQtBuilder, QmlFile, QmlModule};
use std::path::{Path, PathBuf};

fn collect(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        // `qml/tests` holds the QML unit tests (tools/run-gui-tests.sh); they must
        // not end up in the app's module or resources.
        if p == Path::new("qml/tests") {
            continue;
        }
        if p.is_dir() {
            collect(&p, ext, out);
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ext.contains(&e))
        {
            out.push(p);
        }
    }
}

/// Where the build came from: a short commit id (or `WHINCHAT_BUILD_ID` from the environment),
/// `unknown` without one. It only goes into an opt-in crash report.
fn build_id() -> String {
    println!("cargo:rerun-if-env-changed=WHINCHAT_BUILD_ID");
    if let Ok(id) = std::env::var("WHINCHAT_BUILD_ID") {
        let id: String = id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(16)
            .collect();
        if !id.is_empty() {
            return id;
        }
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    };
    // Run again when the checkout moves, not only when the sources change: else the id goes stale.
    let mut watched = vec!["HEAD".to_string(), "packed-refs".to_string()];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        if let Some(p) = git(&["rev-parse", "--git-path", &name])
            && Path::new(&p).exists()
        {
            println!("cargo:rerun-if-changed={p}");
        }
    }
    git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|t| t.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unknown".to_string())
}

fn main() {
    println!("cargo:rustc-env=WHINCHAT_BUILD_ID={}", build_id());
    println!("cargo:rerun-if-changed=qml");
    println!("cargo:rerun-if-changed=src/bridge");
    println!("cargo:rerun-if-changed=cpp");
    let mut files = Vec::new();
    collect(
        Path::new("qml"),
        &["qml", "js", "svg", "ttf", "otf", "png"],
        &mut files,
    );
    assert!(
        !files.iter().any(|p| p.starts_with("qml/tests")),
        "QML tests must not be bundled"
    );
    let (qml, assets): (Vec<_>, Vec<_>) = files
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .partition(|p| {
            std::path::Path::new(p)
                .extension()
                .is_some_and(|e| e == "qml")
        });
    // `Theme` (tokens) and `Util` (helpers) are singletons besides `App`.
    let qml = qml
        .into_iter()
        .map(|p| QmlFile::from(&p).singleton(p == "qml/Theme.qml" || p == "qml/Util.qml"));
    CxxQtBuilder::new_qml_module(QmlModule::new("eu.whinchat.app").qml_files(qml))
        .qrc_resources(assets)
        .qt_module("Quick")
        .qt_module("QuickControls2")
        .qt_module("WebEngineQuick")
        // The voice messages (docs/media.md): the sound output and the microphone.
        .qt_module("Multimedia")
        .include_dir("cpp")
        .cpp_file("cpp/webview_init.cpp")
        .cpp_file("cpp/audio_io.cpp")
        // The devices of calls: the lists, the live speaker and the camera.
        .cpp_file("cpp/call_devices.cpp")
        .files([
            "src/bridge/ai.rs",
            "src/bridge/app.rs",
            "src/bridge/calendar.rs",
            "src/bridge/calls.rs",
            "src/bridge/comfort.rs",
            "src/bridge/contacts.rs",
            "src/bridge/convo.rs",
            "src/bridge/focus.rs",
            "src/bridge/crashreports.rs",
            "src/bridge/devices.rs",
            "src/bridge/linkpreviews.rs",
            "src/bridge/media.rs",
            "src/bridge/models.rs",
            "src/bridge/messaging.rs",
            "src/bridge/notifications.rs",
            "src/bridge/quick.rs",
            "src/bridge/privlock.rs",
            "src/bridge/mls.rs",
            "src/bridge/pgp.rs",
            "src/bridge/sched.rs",
            "src/bridge/windows.rs",
        ])
        .build();
}
