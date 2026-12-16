#![no_main]
//! The front end's settings file: whatever it holds, the settings are valid.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::settings::{Settings, valid_language, valid_theme};

fuzz_target!(|data: &[u8]| {
    let path = whinchat_fuzz::file_with("settings.json", data);
    let s = Settings::load(&path, Some("de_DE.UTF-8"));
    assert!(valid_language(&s.language) && valid_theme(&s.theme));
    if let Some(text) = whinchat_fuzz::text(data) {
        let _ = whinchat_fuzz::settings::language_from_locale(Some(text));
    }
});
