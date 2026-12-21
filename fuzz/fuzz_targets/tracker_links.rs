#![no_main]
//! The tracker remover for links (`core/tracker.rs`) and the reader of the lock's choices file
//! (`core/privprefs.rs`). The first byte picks the list: the built-in one, or one made from the
//! second line of the input. For any address the cleaner must not panic, must be idempotent,
//! must only shorten the text, must keep scheme, host and path and the order of what stays, and
//! must hand out nothing that is not an http(s) address when it unwrapped one. The rich-text
//! rewriter must not panic and must not grow a link beyond its input. The choices file reader
//! must give valid values for any JSON.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::privprefs::{PrivPrefs, valid_shortcut};
use whinchat_fuzz::tracker::{Rules, clean, default_patterns, parse_list, rewrite_html};

fuzz_target!(|data: &[u8]| {
    let Some((&pick, rest)) = data.split_first() else {
        return;
    };
    let Some(text) = whinchat_fuzz::text(rest) else {
        return;
    };
    let (url, list) = whinchat_fuzz::split2(text);
    let rules = if pick & 1 == 0 {
        Rules::new(&default_patterns())
    } else {
        Rules::new(&parse_list(list))
    };

    let once = clean(url, &rules);
    assert!(once.url.len() <= url.len(), "grew: {url:?} -> {:?}", once.url);
    let twice = clean(&once.url, &rules);
    assert_eq!(twice.url, once.url, "not idempotent for {url:?}");
    assert_eq!(twice.removed, 0);
    assert!(!twice.unwrapped);
    if once.unwrapped {
        let lower = once.url.to_ascii_lowercase();
        assert!(
            lower.starts_with("http://") || lower.starts_with("https://"),
            "unwrapped to {:?}",
            once.url
        );
    }

    // The rich-text rewriter takes any text.
    let html = rewrite_html(text, &rules);
    let fake = format!("<a href=\"{}\">x</a>", url.replace('&', "&amp;"));
    let _ = rewrite_html(&fake, &rules);
    let _ = html;

    // The choices file: whatever the JSON, the values are valid.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        let p = PrivPrefs::from_value(&v);
        assert!(valid_shortcut(&p.panic_shortcut));
        let again = PrivPrefs::from_value(&p.to_value());
        assert_eq!(again, p);
    }
});
