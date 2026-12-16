#![no_main]
//! The plugin manifest, the permission file and the answer a GIF plugin hands back: all three
//! are untrusted bytes. A manifest that parses must be consistent (hosts only with the network
//! permission, a plain module file name).
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = whinchat_plugins::manifest::parse(data) {
        assert_eq!(
            m.permissions.contains(&whinchat_plugins::Permission::HttpGet),
            !m.hosts.is_empty()
        );
        assert!(!m.module.contains('/') && !m.module.starts_with('.'));
    }
    let _ = whinchat_plugins::fuzzing::parse_permissions(data);
    let _ = whinchat_plugins::gif::parse_response(data);
});
