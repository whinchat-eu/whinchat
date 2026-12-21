//! The sample plugin (plugins/gif-search-mock, a MOCK provider: no real service) through the
//! whole path: scan, hash check, permission prompt model, host API, answer validation.
//!
//! The module is built by `scripts/build-plugins.sh [out]` (needs the wasm32 target). The test
//! reads it from `$WHINCHAT_PLUGIN_DIST` or `<repo>/plugins/dist`, and SKIPS (says so on stderr)
//! when it is not built, so the normal workspace test does not need the target.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use whinchat_plugin_host::runtime::{CallContext, Error, Limits, Plugin, Runtime};
use whinchat_plugins::gif::{self, Error as GifError, GifHit};
use whinchat_plugins::{HttpError, MockHttp, Permission, PermissionStore, scan};

/// A search the way the interface does it, with the module in-process (the process
/// boundary is tested in `process.rs`).
fn search(
    rt: &Runtime,
    plugin: &Plugin,
    ctx: &CallContext,
    q: &str,
) -> Result<Vec<GifHit>, GifError> {
    let request = gif::request(q)?;
    let out = plugin
        .call(rt, &request, ctx)
        .map_err(|e| GifError::Run(e.to_string()))?;
    gif::parse_response(&out.response)
}

fn dist() -> Option<PathBuf> {
    let dir = std::env::var_os("WHINCHAT_PLUGIN_DIST").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/dist"),
        PathBuf::from,
    );
    if dir.join("gif-search-mock/manifest.json").is_file() {
        Some(dir)
    } else {
        eprintln!(
            "SKIPPED: sample plugin not built (run scripts/build-plugins.sh; needs the wasm32-unknown-unknown target)"
        );
        None
    }
}

const GOOD: &str = r#"{"results":[{"title":"Cat","url":"https://gifs.example.invalid/cat.gif","preview_url":"https://gifs.example.invalid/cat.png"}]}"#;

#[test]
fn search_through_the_sample_plugin() {
    let Some(dir) = dist() else { return };
    let (plugins, bad) = scan(&dir);
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(plugins.len(), 1);
    let rt = Runtime::new(Limits::default()).unwrap();
    let plugin = rt.load(&plugins[0]).unwrap();
    let manifest = plugin.manifest().clone();

    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    let http = MockHttp::provider(move |u| {
        s2.lock().unwrap().push(u.as_str().to_string());
        Ok(GOOD.as_bytes().to_vec())
    });

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = PermissionStore::open(&store_dir.path().join("permissions.json")).unwrap();
    let ctx = |store: &PermissionStore| CallContext {
        granted: store.granted(&manifest),
        http: http.clone(),
    };

    // Default: nothing granted, the plugin gets "denied" and the mock is never asked.
    let r = search(&rt, &plugin, &ctx(&store), "cat");
    assert!(
        matches!(r, Err(GifError::Plugin(ref e)) if e.contains("not granted")),
        "{r:?}"
    );
    assert!(seen.lock().unwrap().is_empty());

    // The user grants the network permission.
    store.grant(&manifest, Permission::HttpGet).unwrap();
    let hits = search(&rt, &plugin, &ctx(&store), "a cat & more/ü").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Cat");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        ["https://gifs.example.invalid/v1/search?q=a%20cat%20%26%20more%2F%C3%BC"]
    );

    // Revoked: denied again at the next call.
    store.revoke(&manifest.name, Permission::HttpGet).unwrap();
    assert!(matches!(
        search(&rt, &plugin, &ctx(&store), "cat"),
        Err(GifError::Plugin(_))
    ));
    assert_eq!(seen.lock().unwrap().len(), 1);

    // Bad queries never reach the plugin.
    store.grant(&manifest, Permission::HttpGet).unwrap();
    for q in ["", "   ", "a\nb", &"x".repeat(101)] {
        assert!(
            matches!(
                search(&rt, &plugin, &ctx(&store), q),
                Err(GifError::BadQuery)
            ),
            "{q:?}"
        );
    }
    // A query with a backslash is refused by the plugin itself.
    assert!(matches!(
        search(&rt, &plugin, &ctx(&store), "a\\b"),
        Err(GifError::Plugin(_))
    ));
}

#[test]
fn a_hostile_provider_answer_is_rejected_by_the_host() {
    let Some(dir) = dist() else { return };
    let (plugins, _) = scan(&dir);
    let rt = Runtime::new(Limits::default()).unwrap();
    let plugin = rt.load(&plugins[0]).unwrap();
    let granted: BTreeSet<_> = [Permission::HttpGet, Permission::Log].into();
    for body in [
        r#"{"results":[{"title":"x","url":"javascript:alert(1)","preview_url":"https://gifs.example.invalid/a"}]}"#.to_string(),
        r#"{"results":[{"title":"x","url":"http://gifs.example.invalid/a","preview_url":"https://gifs.example.invalid/a"}]}"#.to_string(),
        "not json".to_string(),
        "x".repeat(100_000),
    ] {
        let b = body.clone().into_bytes();
        let ctx = CallContext { granted: granted.clone(), http: MockHttp::provider(move |_| Ok(b.clone())) };
        let r = search(&rt, &plugin, &ctx, "cat");
        assert!(r.is_err(), "{body:.40}");
    }
    // The provider fails: the plugin reports it, the host gets a clean error.
    let ctx = CallContext {
        granted,
        http: MockHttp::provider(|_| Err(HttpError::Failed("down".into()))),
    };
    assert!(matches!(
        search(&rt, &plugin, &ctx, "cat"),
        Err(GifError::Plugin(_))
    ));
}

#[test]
fn a_changed_module_is_not_loaded_and_loses_its_grants() {
    let Some(dir) = dist() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dst = tmp.path().join("gif-search-mock");
    std::fs::create_dir_all(&dst).unwrap();
    for f in ["manifest.json", "gif_search_mock.wasm"] {
        std::fs::copy(dir.join("gif-search-mock").join(f), dst.join(f)).unwrap();
    }
    let (ok, bad) = scan(tmp.path());
    assert_eq!((ok.len(), bad.len()), (1, 0));
    let mut m = ok[0].manifest.clone();
    let mut store = PermissionStore::in_memory();
    store.grant(&m, Permission::HttpGet).unwrap();
    // Tamper with the module.
    let mut bytes = std::fs::read(dst.join("gif_search_mock.wasm")).unwrap();
    bytes.push(0);
    std::fs::write(dst.join("gif_search_mock.wasm"), &bytes).unwrap();
    let (ok, bad) = scan(tmp.path());
    assert_eq!((ok.len(), bad.len()), (0, 1));
    // Even with a re-hashed manifest the old grants do not apply.
    m.sha256 = sha2_of(&bytes);
    assert!(store.granted(&m).is_empty());
    let _ = Error::Internal; // the error type is public API
}

fn sha2_of(b: &[u8]) -> [u8; 32] {
    let hex = whinchat_plugins::registry::sha256_hex(b);
    let mut d = [0u8; 32];
    for (i, x) in d.iter_mut().enumerate() {
        *x = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
    }
    d
}
