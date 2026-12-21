#![no_main]
//! The organisation's policy file: whatever it holds, parsing never panics, the
//! merged policy answers every question, and a server address never matches by
//! accident.
use libfuzzer_sys::fuzz_target;
use whinchat_policy::{Policy, PolicyView, host_of, parse};

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    // The policy text, then after the last blank line the address a server is checked for.
    let (policy, address) = text.rsplit_once("\n\n").unwrap_or((text, ""));
    if let Ok((layer, _warnings)) = parse(policy) {
        let layers = vec![("a.toml".to_string(), layer.clone()), ("b.toml".to_string(), layer)];
        let view: PolicyView = Policy::merge(&layers, Vec::new(), Vec::new()).into();
        for backend in ["corp", "talk", "matrix", "telegram", "other"] {
            let _ = view.check_account(backend, Some(address), true);
            let _ = view.check_account(backend, None, false);
            let _ = view.check_server(backend, address);
        }
        for key in whinchat_policy::LOCKABLE {
            let _ = view.check_setting(key, true);
            let _ = view.effective(key, false);
        }
        let _ = view.history_cap_days();
        let _ = view.check_plugins();
    }
    let _ = host_of(address);
});
