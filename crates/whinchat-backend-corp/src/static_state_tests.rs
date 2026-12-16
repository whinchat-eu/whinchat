// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps shared state out of the crate. With one process for each account,
//! a `static` that holds mutable or lazily made state would mix accounts. So
//! every `static` and `thread_local!` of `src/` outside the test files must
//! either be a `Scoped` value (one for each backend instance, see
//! [`crate::instance`]) or be listed, with its reason, in
//! `static_allowlist.txt` next to `Cargo.toml`. The test also refuses
//! `Box::leak` and `set_var` in the crate's code, and entries of the list
//! that no longer match anything.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs")
            && !p
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("_tests.rs")
        {
            out.push(p);
        }
    }
}

/// `file::NAME` of every `static` item (and `static` inside a
/// `thread_local!`) that is not a `Scoped` one.
fn found(root: &Path) -> BTreeSet<String> {
    let src = root.join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    let mut out = BTreeSet::new();
    for f in files {
        let rel = f
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            // `[pub[(..)]] static [mut] NAME:` (not a `'static` lifetime).
            let t = t.strip_prefix("pub").map_or(t, |r| {
                let r = r.trim_start();
                if r.starts_with('(') {
                    r.split_once(')').map_or(r, |(_, rest)| rest.trim_start())
                } else {
                    r
                }
            });
            let Some(rest) = t.strip_prefix("static ") else {
                continue;
            };
            let rest = rest.strip_prefix("mut ").unwrap_or(rest);
            let Some((name, _)) = rest.split_once(':') else {
                continue;
            };
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                continue;
            }
            // The declaration up to its `;` (it may span lines).
            let mut decl = String::new();
            for l in &lines[i..] {
                decl.push_str(l);
                if l.contains(';') {
                    break;
                }
            }
            let ty = decl.split_once(':').map_or("", |(_, r)| r);
            let ty = ty.split_once('=').map_or(ty, |(t, _)| t);
            if ty.contains("Scoped<") {
                continue;
            }
            out.insert(format!("{rel}::{name}"));
        }
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            // (This file's own text names them.)
            assert!(
                rel == "static_state_tests.rs"
                    || !(t.contains("Box::leak") || t.contains("set_var(")),
                "{rel}:{}: `Box::leak` and `set_var` are not used in this crate",
                i + 1
            );
        }
    }
    out
}

fn allowed() -> BTreeSet<String> {
    include_str!("../static_allowlist.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (key, reason) = l.split_once(" | ").unwrap_or_else(|| {
                panic!("an allowlist line is `file::NAME | reason`: {l:?}");
            });
            assert!(!reason.trim().is_empty(), "{key}: no reason");
            key.trim().to_string()
        })
        .collect()
}

#[test]
fn a_static_is_scoped_to_an_instance_or_listed_with_its_reason() {
    let found = found(Path::new(env!("CARGO_MANIFEST_DIR")));
    let allowed = allowed();
    let unlisted: Vec<_> = found.difference(&allowed).collect();
    assert!(
        unlisted.is_empty(),
        "a static outside `Scoped` would be shared by every account of the process. Make it a \
         `Scoped` static (see instance.rs) or a field of the instance's state; or, if it is \
         immutable data (a table, a compiled regex) or test code, list it in \
         static_allowlist.txt with the reason: {unlisted:#?}"
    );
    let stale: Vec<_> = allowed.difference(&found).collect();
    assert!(
        stale.is_empty(),
        "static_allowlist.txt lists statics that are gone: {stale:#?}"
    );
}

#[test]
fn the_scan_sees_a_plain_static_and_skips_a_scoped_one() {
    let dir = std::env::temp_dir().join(format!("whinchat-static-scan-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/x.rs"),
        "static A: Mutex<u8> = Mutex::new(0);\nstatic B: Scoped<\n    Mutex<u8>> = Scoped::new(|| Mutex::new(0));\nfn f(_: &'static str) {}\nthread_local! {\n    pub(super) static C: Cell<u8> = const { Cell::new(0) };\n}\n",
    )
    .unwrap();
    let got: Vec<_> = found(&dir).into_iter().collect();
    assert_eq!(got, ["x.rs::A", "x.rs::C"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
