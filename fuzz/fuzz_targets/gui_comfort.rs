#![no_main]
//! The comfort lists of the settings file (`core/comfort.rs`: emoji used last, mutes with an end
//! time, conversations marked as unread): whatever the JSON holds, the lists are within their
//! limits, a round trip changes nothing, and the clock questions never fail.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::comfort::{Comfort, MAX_ENTRIES, MAX_RECENT_EMOJI, MuteFor};

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else { return };
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    let mut c = Comfort::from_value(&value);
    assert!(c.recent_emoji.len() <= MAX_RECENT_EMOJI);
    assert!(c.mutes.len() <= MAX_ENTRIES && c.marked_unread.len() <= MAX_ENTRIES);
    assert_eq!(Comfort::from_value(&c.to_value()), c);
    // Any time: nothing panics, and what expired is gone afterwards.
    let now = i64::from(text.len() as u32) * 1_000_003;
    let _ = c.muted_keys(now);
    let _ = c.has_expired(now);
    c.expire(now);
    assert!(!c.has_expired(now));
    // The text is also used as an emoji, a key and a mute name.
    c.use_emoji(text);
    c.mute(text, MuteFor::parse(text).unwrap_or(MuteFor::Forever), now);
    c.set_marked_unread(text, true);
    c.forget_account(text);
    assert!(c.recent_emoji.len() <= MAX_RECENT_EMOJI);
});
