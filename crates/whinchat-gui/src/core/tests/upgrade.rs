//! Profiles written by earlier versions (`testdata/profiles/`, see the README there) open in
//! this one with everything in them: accounts, settings, the draft, the scheduled message, the
//! cached history, the bookmark, the `OpenPGP` key list and the MLS state. The fixtures are
//! copied to a temporary folder first; the keyring is a store in memory filled from the dump.

use serde_json::Value;

use super::*;
use crate::core::cache::{DataKey, KeyRecord, KeyStore, MemoryKeyStore};

/// What a profile of one version holds (later versions hold more).
pub(super) struct Fixture {
    pub(super) name: &'static str,
    pub(super) sched: bool,
    pub(super) quick: bool,
    pub(super) pgp: bool,
    pub(super) mls: bool,
}

pub(super) const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "p6",
        sched: false,
        quick: false,
        pgp: false,
        mls: false,
    },
    Fixture {
        name: "p7",
        sched: true,
        quick: true,
        pgp: true,
        mls: false,
    },
    Fixture {
        name: "p8",
        sched: true,
        quick: true,
        pgp: true,
        mls: false,
    },
    Fixture {
        name: "p9",
        sched: true,
        quick: true,
        pgp: true,
        mls: false,
    },
    Fixture {
        name: "p10",
        sched: true,
        quick: true,
        pgp: true,
        mls: false,
    },
    Fixture {
        name: "p11",
        sched: true,
        quick: true,
        pgp: true,
        mls: true,
    },
];

pub(super) fn source(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/profiles")
        .join(name)
}

/// The XDG folders below `dir`, as the program finds them (the generator used the same).
pub(super) fn paths_in(dir: &std::path::Path) -> LocalPaths {
    let d = dir.to_path_buf();
    LocalPaths::standard(&move |v: &str| {
        let sub = match v {
            "HOME" => "home",
            "XDG_CONFIG_HOME" => "c",
            "XDG_DATA_HOME" => "d",
            "XDG_CACHE_HOME" => "x",
            "XDG_STATE_HOME" => "s",
            _ => return None,
        };
        Some(d.join(sub).to_string_lossy().into_owned())
    })
}

pub(super) fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (f, t) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&f, &t);
        } else {
            std::fs::copy(&f, &t).unwrap();
        }
    }
}

/// The keyring of the fixture: entry name to `v1:<key hex>:<counter>`.
pub(super) fn keyring(name: &str) -> Arc<MemoryKeyStore> {
    let keys = Arc::new(MemoryKeyStore::default());
    let text = std::fs::read_to_string(source(name).join("keyring.json")).unwrap();
    let dump: serde_json::Map<String, Value> = serde_json::from_str(&text).unwrap();
    for (entry, v) in dump {
        let mut parts = v.as_str().unwrap().split(':');
        assert_eq!(parts.next(), Some("v1"));
        let record = KeyRecord {
            key: DataKey::from_hex(parts.next().unwrap()).unwrap(),
            counter: parts.next().unwrap().parse().unwrap(),
        };
        keys.store(&entry, &record).unwrap();
    }
    keys
}

/// The service cannot be reached: what is shown comes from the files.
pub(super) fn offline() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1", "p2"]);
    *f.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        *f.convs_error.lock().unwrap() = Some(ErrorKind::Network);
        *f.messages_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    f
}

pub(super) fn open(dir: &TempDir, keys: &Arc<MemoryKeyStore>) -> Harness {
    let keys = keys.clone();
    start_in(dir.clone(), &offline(), move |cfg, d| {
        cfg.paths = paths_in(d);
        // The stored language counts, not the one of the test runs.
        cfg.language_override = None;
        cfg.key_store = Some(keys as Arc<dyn KeyStore>);
    })
}

pub(super) async fn everything_is_there(h: &Harness, fx: &Fixture, round: &str) {
    let at = format!("{} ({round})", fx.name);
    until_ok(&format!("{at}: accounts"), || {
        h.core.accounts_rows().len() == 2
    })
    .await;
    let rows = h.core.accounts_rows();
    let row = |id: &str| {
        rows.iter()
            .find(|r| r.account_id == id)
            .unwrap_or_else(|| panic!("{at}: {id}"))
    };
    let areas = h.core.areas_rows();
    let office = areas
        .iter()
        .find(|a| a.name == "Office")
        .unwrap_or_else(|| panic!("{at}: area"));
    let p1 = row("corp:p1");
    assert_eq!(
        (
            p1.label.as_str(),
            p1.color.as_str(),
            p1.abbr.as_str(),
            p1.area_id.as_str()
        ),
        ("Work Demo", "#3366cc", "WD", office.area_id.as_str()),
        "{at}: account"
    );
    assert_eq!(row("corp:p2").label, "Club Demo", "{at}");
    let s = h.core.snapshot();
    assert_eq!(
        (
            s.language.as_str(),
            s.theme.as_str(),
            s.notification_hide_content
        ),
        ("de", "dark", true),
        "{at}: settings"
    );
    until_ok(&format!("{at}: draft"), || {
        !h.core.draft_of("corp:p1", "c2").is_empty()
    })
    .await;
    let draft: Value = serde_json::from_str(&h.core.draft_of("corp:p1", "c2")).unwrap();
    assert_eq!(draft["text"], "draft for the fixture", "{at}");
    let reply: Value =
        serde_json::from_str(draft["replyTo"].as_str().unwrap_or("null")).unwrap_or_default();
    assert_eq!(reply["id"], "m1", "{at}: reply of the draft: {draft}");
    // The history of the cache, with the service unreachable.
    // The conversation is listed (the account's cache is read) before it is opened.
    until_ok(&format!("{at}: cached conversations"), || {
        h.core
            .conversation_rows()
            .iter()
            .any(|c| c.account_id == "corp:p1" && c.title == "Demo Bravo")
    })
    .await;
    h.select("corp:p1", "c1");
    until_ok(&format!("{at}: cached history"), || {
        let texts: Vec<_> = h.core.message_rows().into_iter().map(|m| m.text).collect();
        texts == ["one", "two"]
    })
    .await;
    if fx.sched {
        until_ok(&format!("{at}: scheduled"), || {
            h.core
                .sched_view()
                .items_json
                .contains("scheduled for the fixture")
        })
        .await;
        assert_eq!(h.core.sched_view().status, "stored", "{at}");
    }
    if fx.quick {
        until_ok(&format!("{at}: bookmark"), || {
            h.core.quick_bookmarks("", "", "").contains("fixture note")
        })
        .await;
        assert_eq!(h.core.quick_view().status, "stored", "{at}");
    }
    if fx.pgp {
        let v: Value = serde_json::from_str(&h.core.pgp_view_json()).unwrap();
        assert_eq!(v["status"], "stored", "{at}: {v}");
        assert_eq!(v["enabled"], true, "{at}");
        assert!(
            v["contacts"]
                .to_string()
                .contains("fixture@example.invalid"),
            "{at}: {v}"
        );
    }
    if fx.mls {
        let v: Value = serde_json::from_str(&h.core.mls_view_json()).unwrap();
        assert_eq!(
            (&v["status"], &v["enabled"]),
            (&"stored".into(), &true.into()),
            "{at}: {v}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_of_earlier_versions_open_with_everything_in_them() {
    for fx in FIXTURES {
        assert!(source(fx.name).is_dir(), "fixture {} is missing", fx.name);
        let dir = temp_dir(&format!("upgrade-{}", fx.name));
        for sub in ["c", "d", "x", "s"] {
            if source(fx.name).join(sub).is_dir() {
                copy_dir(&source(fx.name).join(sub), &dir.join(sub));
            }
        }
        let keys = keyring(fx.name);
        let h = open(&dir, &keys);
        everything_is_there(&h, fx, "first start").await;
        h.core.shutdown();
        drop(h);
        // Written back by this version, read again.
        let h = open(&dir, &keys);
        everything_is_there(&h, fx, "second start").await;
        h.core.shutdown();
    }
}
