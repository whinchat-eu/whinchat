//! Builds the cxx-qt bridge and registers every file under `qml/` in the QML
//! module `eu.whinchat.app` (QML files) and in the resource system (assets).

use cxx_qt_build::{CxxQtBuilder, QmlModule};
use std::path::{Path, PathBuf};

fn collect(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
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
    let mut qml = Vec::new();
    collect(
        Path::new("qml"),
        &["qml", "svg", "ttf", "otf", "png"],
        &mut qml,
    );
    let qml: Vec<String> = qml
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    CxxQtBuilder::new_qml_module(QmlModule::new("eu.whinchat.app").qml_files(qml))
        .qt_module("Quick")
        .qt_module("QuickControls2")
        .files(["src/bridge/app.rs"])
        .build();
}
