#![no_main]
//! The message text renderer of the front end (`core/markdown.rs`) and the mention
//! resolver of the composer (`core/mention.rs`): any text, any mention ranges.
//! The output must hold nothing but the allowed tags with safe addresses, and the
//! work stays bounded (the 10 s limit of the fuzzer is the bound).
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::markdown::{check_tags, render, safe_url, strip};
use whinchat_fuzz::mention::{Picked, parse_picked, picked_of, resolve};
use whinchat_protocol::{AccountId, Mention};

fuzz_target!(|data: &[u8]| {
    // The first four bytes make two mention ranges, the rest is the text.
    let (head, rest) = data.split_at(data.len().min(4));
    let Some(text) = whinchat_fuzz::text(rest) else {
        return;
    };
    let range = |a: Option<&u8>, b: Option<&u8>| Mention {
        start: usize::from(a.copied().unwrap_or(0)),
        len: usize::from(b.copied().unwrap_or(0)),
        account_or_user_id: AccountId("u".into()),
    };
    let mentions = [range(head.first(), head.get(1)), range(head.get(2), head.get(3))];
    let r = render(text, &mentions);
    if let Err(why) = check_tags(&r.html) {
        panic!("{why} in {:?}", r.html);
    }
    assert!(
        r.plain
            .chars()
            .all(|c| !c.is_control() || c == '\n' || c == '\t')
    );
    let _ = strip(text);
    // A rendered link target passes the address check again.
    if let Some(url) = safe_url(text.trim()) {
        assert!(url.to_ascii_lowercase().starts_with("http"));
    }
    // Resolving what the ranges say gives ranges inside the text.
    let n = text.chars().count();
    for m in resolve(
        text,
        &[Picked {
            label: format!("@{}", text.chars().take(8).collect::<String>()),
            id: "u".into(),
        }],
    ) {
        assert!(m.start + m.len <= n);
    }
    let _ = picked_of(text, &mentions);
    let _ = parse_picked(text);
});
