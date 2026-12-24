//! The corporate backend's first account lives in the app's folders themselves, beside the
//! interface's files, and its sandbox keeps every top-level entry except a deny list
//! (`whinchat-sandbox`, `NOT_THE_FIRST_ACCOUNTS`). A file the interface writes there and the
//! list forgets is open to a compromised host of that account. These tests take every name
//! the interface uses, put it into all four app folders and check that the host gets none.

use std::ffi::OsString;
use std::path::Path;

use super::super::LocalPaths;

/// Names the source scan finds that are not top-level entries of an app folder written by
/// the interface, each with the reason.
const NOT_INTERFACE_FILES: &[&str] = &[
    // The corporate backend's own files of its first account (`backend-corp` writes them in
    // its config and state folders); the interface only deletes them with "delete all".
    "chat-names.json",
    "downloads.json",
    // Inside the cache folder (`<data>/whinchat/cache`), which is denied as a whole.
    "settings.json",
    "rotation.journal",
    // Not in an app folder: the desktop's files, `/proc`, temporary folders, the name of an
    // outgoing voice message, the app folder's own name.
    ".",
    ".config",
    "comm",
    "xdg",
    "whinchat",
    "whinchat-crash-reports",
    "voice-message.ogg",
];

/// What Qt writes into the app folders by itself (`QStandardPaths::CacheLocation` and
/// `AppDataLocation` are `<XDG dir>/whinchat`): the QML engine's compiled code, which it loads
/// again on the next start, the graphics pipeline cache and the web engine's storage.
const QT_ENTRIES: &[&str] = &[
    "qmlcache",
    "qtpipelinecache-x86_64-little_endian-lp64",
    "qtshadercache-x86_64-little_endian-lp64",
    "QtWebEngine",
];

/// The names of entries the interface's code joins to a folder or keeps in a file-name
/// constant, outside of tests: `.join("name")` and `const X_FILE/X_DIR/MARKER/...: &str`.
/// shortcut: a name built at run time (`format!`) or kept in a constant of another crate is
/// not seen; such a name has to be added to `the_paths_of_a_normal_run` by hand.
fn names_in_the_source() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut names = Vec::new();
    for dir in ["whinchat-gui/src", "whinchat-crashreport/src"] {
        scan(&root.join(dir), &mut names);
    }
    assert!(names.len() > 20, "the scan found too little: {names:?}");
    names.sort();
    names.dedup();
    names
}

fn scan(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                scan(&path, out);
            }
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs")
            || name == "tests.rs"
            || name.ends_with("_tests.rs")
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // An inline test module ends the code that runs.
        let code = text
            .match_indices("#[cfg(test)]\nmod ")
            .find(|(i, m)| {
                text[i + m.len()..]
                    .lines()
                    .next()
                    .is_some_and(|l| l.trim_end().ends_with('{'))
            })
            .map_or(&text[..], |(i, _)| &text[..i]);
        // (`[..].join(", ")` of a list is no path: only names made of name characters.)
        for piece in code.split(".join(\"").skip(1) {
            if let Some((lit, _)) = piece.split_once("\")")
                && !lit.is_empty()
                && lit
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                out.push(lit.to_string());
            }
        }
        for line in code.lines() {
            let line = line.trim_start().trim_start_matches("pub ").trim_start();
            let Some(rest) = line.strip_prefix("const ") else {
                continue;
            };
            let Some((ident, value)) = rest.split_once(": &str = \"") else {
                continue;
            };
            let file_const = ["FILE", "DIR", "MARKER", "JOURNAL"]
                .iter()
                .any(|s| ident == *s || ident.ends_with(&format!("_{s}")));
            if let Some((lit, _)) = value.split_once('"')
                && (file_const || is_file_name(lit))
            {
                out.push(lit.to_string());
            }
        }
    }
}

/// `stem.ext`: one dot, a plain stem, a short lower-case extension (`gui.json`).
fn is_file_name(s: &str) -> bool {
    s.split_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && (2..=6).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_lowercase())
    })
}

fn file_names(paths: impl IntoIterator<Item = std::path::PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

#[test]
fn the_source_scan_sees_the_files_of_the_interface() {
    let names = names_in_the_source();
    for known in [
        "gui.json",
        "devices.json",
        "mentions-seen.json",
        "mls-state.bin",
        "pgp-keys.bin",
        "privacy.json",
        "running.marker",
        "rotate-keys-on-next-start",
        "crash-reports",
    ] {
        assert!(names.iter().any(|n| n == known), "{known} not found");
    }
}

#[test]
fn the_first_corp_account_gets_no_file_of_the_interface() {
    let tmp = super::temp_dir("sandboxlist");
    let base = tmp.to_path_buf();
    let xdg: Vec<(&str, std::path::PathBuf)> = [
        ("XDG_CONFIG_HOME", "c"),
        ("XDG_DATA_HOME", "d"),
        ("XDG_CACHE_HOME", "x"),
        ("XDG_STATE_HOME", "s"),
    ]
    .into_iter()
    .map(|(v, d)| (v, base.join(d)))
    .collect();
    let var = |k: &str| {
        xdg.iter()
            .find(|(v, _)| *v == k)
            .map(|(_, p)| p.to_string_lossy().into_owned())
    };
    // The paths of a normal run.
    let p = LocalPaths::standard(&var);
    let mut names = file_names(
        [
            p.settings.clone(),
            p.store.clone(),
            p.traffic.clone(),
            p.backup.clone(),
            p.update_state.clone(),
            p.cache_dir.clone(),
            p.drafts.clone(),
            p.contacts.clone(),
            p.quick.clone(),
            p.plugin_dir.clone(),
            p.plugin_state.clone(),
            p.ai_state.clone(),
            p.ai_models.clone(),
            p.rules_file(),
        ]
        .into_iter()
        .flatten()
        .chain(p.extra.clone())
        .chain(p.sched_doomed())
        .chain(crate::core::convo::mentions::seen_file(&p.drafts)),
    );
    names.extend(names_in_the_source());
    names.extend(QT_ENTRIES.iter().map(|n| (*n).to_string()));
    // The lock of the running interface, held while it runs.
    names.push(".instance.lock".into());
    names.retain(|n| !NOT_INTERFACE_FILES.contains(&n.as_str()));
    names.sort();
    names.dedup();
    // Every name, in every app folder, plus the corporate backend's own file as a control.
    let apps: Vec<_> = xdg.iter().map(|(_, d)| d.join("whinchat")).collect();
    // A half-written file of the interface (`fsutil::write_private_atomic`, the sealed
    // stores) at the moment the host starts or left by a crash: Landlock ties the rule to the
    // file, which the rename then makes the real one. And a further set-aside copy.
    let pid = std::process::id();
    let temps: Vec<String> = names
        .iter()
        .flat_map(|n| {
            [
                format!("{n}.{pid}-0.tmp"),
                format!("{n}.unreadable-2"),
                format!("{n}.rejected-2"),
            ]
        })
        .chain([format!(".{pid}-1.tmp")])
        .collect();
    names.extend(temps);
    for app in &apps {
        std::fs::create_dir_all(app).unwrap();
        for n in names.iter().map(String::as_str).chain(["chat-names.json"]) {
            std::fs::write(app.join(n), "x").unwrap();
        }
    }
    let env = |k: &str| var(k).map(OsString::from);
    let setup = whinchat_sandbox::HostSetup {
        backend: "corp".into(),
        ..whinchat_sandbox::HostSetup::default()
    };
    let profile = whinchat_sandbox::Profile::for_host(&setup, &env).unwrap();
    let granted: Vec<_> = profile.rw_files.iter().chain(&profile.rw_dirs).collect();
    let leaked: Vec<_> = granted
        .iter()
        .filter(|g| apps.iter().any(|a| g.parent() == Some(a.as_path())))
        .filter_map(|g| g.file_name()?.to_str())
        .filter(|n| names.iter().any(|x| x == n))
        .collect();
    let mut leaked = leaked;
    leaked.sort_unstable();
    leaked.dedup();
    assert!(leaked.is_empty(), "the first corp account gets {leaked:?}");
    // The control: the account's own files stay its own.
    assert!(
        granted
            .iter()
            .any(|g| g.ends_with("whinchat/chat-names.json")),
        "{granted:?}"
    );
}
