#![no_main]
//! The front end's account store file: read tolerantly, whatever it holds.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::store::StoreData;

fuzz_target!(|data: &[u8]| {
    let path = whinchat_fuzz::file_with("store.json", data);
    let loaded = StoreData::load(&path);
    // What was read is within the bounds and writes out as a file that reads back the same.
    assert!(loaded.accounts.len() <= whinchat_fuzz::store::MAX_ACCOUNTS);
    assert!(loaded.areas.len() <= whinchat_fuzz::store::MAX_AREAS);
    let again = StoreData::from_json_str(&loaded.to_json_string());
    assert_eq!(again.accounts.len(), loaded.accounts.len());
    assert_eq!(again.areas.len(), loaded.areas.len());
    if let Some(text) = whinchat_fuzz::text(data) {
        let _ = StoreData::from_json_str(text);
    }
});
