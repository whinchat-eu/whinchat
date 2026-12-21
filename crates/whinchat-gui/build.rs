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

fn main() {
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
        .include_dir("cpp")
        .cpp_file("cpp/webview_init.cpp")
        .files([
            "src/bridge/app.rs",
            "src/bridge/calendar.rs",
            "src/bridge/contacts.rs",
            "src/bridge/focus.rs",
            "src/bridge/models.rs",
            "src/bridge/messaging.rs",
            "src/bridge/notifications.rs",
            "src/bridge/quick.rs",
            "src/bridge/privlock.rs",
            "src/bridge/pgp.rs",
        ])
        .build();
}
