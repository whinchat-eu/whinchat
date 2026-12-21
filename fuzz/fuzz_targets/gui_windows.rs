#![no_main]
//! The chat windows part of the settings file: whatever the JSON holds, the list stays within
//! its limits, every geometry is a plausible window, and a round trip changes nothing.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::winprefs::{MAX_WINDOWS, WinPrefs};

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else { return };
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    let p = WinPrefs::from_value(&value);
    assert!(p.entries.len() <= 32 && p.open_count() <= MAX_WINDOWS);
    for e in &p.entries {
        assert!(!e.account.is_empty() && !e.conversation.is_empty());
        if let Some(g) = e.geometry {
            assert!(g.w >= 120 && g.h >= 120);
        }
    }
    assert_eq!(WinPrefs::from_value(&p.to_value()), p);
});
