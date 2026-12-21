#![no_main]
//! The update check's releases answer: whatever the server sends, a notice is
//! only a newer, non-draft version with a link on the project's release pages.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::update_parse::{Version, newest_above, release_url_ok};

const REPO: &str = "example/whinchat";

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    let (current, body) = whinchat_fuzz::split2(text);
    let _ = Version::parse(body);
    for cur in [current, "0.1.0", "0.1.0-alpha.1"] {
        let Some(cur) = Version::parse(cur) else {
            continue;
        };
        if let Some(a) = newest_above(&cur, body, REPO) {
            let v = Version::parse(&a.version).expect("an offered version parses");
            assert!(v > cur, "offered {} is not above the running one", a.version);
            assert!(cur.is_prerelease() || !v.is_prerelease(), "pre-release offered to a stable build");
            assert!(release_url_ok(&a.url, REPO), "{}", a.url);
        }
    }
});
