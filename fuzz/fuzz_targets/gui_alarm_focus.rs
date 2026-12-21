#![no_main]
//! The alarm and focus preferences of the settings file and the alarm matching: whatever the
//! JSON holds, the preferences are within their limits, a round trip changes nothing, and
//! matching a text (the second part of the input) never fails.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::alarm::{AlarmPrefs, Probe};
use whinchat_fuzz::focus::FocusPrefs;

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else { return };
    let (json, message) = whinchat_fuzz::split2(text);
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);

    let alarm = AlarmPrefs::from_value(&value);
    assert_eq!(AlarmPrefs::from_value(&alarm.to_value()), alarm);
    let keys = vec![message.chars().take(40).collect::<String>()];
    let _ = alarm.check(&Probe {
        account: message,
        keys: &keys,
        contact: Some(message),
        text: message,
    });

    let focus = FocusPrefs::from_value(&value);
    assert_eq!(FocusPrefs::from_value(&focus.to_value()), focus);
    let _ = focus.rules();
    let _ = focus.due(i64::from(message.len() as u32) * 1000, 3600);
    if let Some(rules) = focus.rules() {
        let _ = rules.blocks(message, message, message, message.len() % 2 == 0);
    }
});
