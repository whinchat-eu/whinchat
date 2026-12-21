#![no_main]
//! The model registry (`whinchat_ai::registry::parse`) and the checked download address. Any
//! bytes: no panic; what parses names only plain files below one https host (a name, default
//! port, no credentials), SHA-256 values of 64 lower-case hex digits and sizes within the caps,
//! and the generated engine configuration names only those files.
use libfuzzer_sys::fuzz_target;
use whinchat_ai::fetch::checked;
use whinchat_ai::registry::{
    MAX_FILE_BYTES, MAX_FILES, MAX_MODEL_BYTES, engine_config, parse, plain_name,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(reg) = parse(data) {
        for m in &reg.models {
            assert!(plain_name(&m.id, 64));
            assert!(!m.host().is_empty() && m.base_url.starts_with("https://"));
            assert!(m.files.len() <= MAX_FILES && m.total_size() <= MAX_MODEL_BYTES);
            let cfg = engine_config(m);
            for f in &m.files {
                assert!(plain_name(&f.name, 64) && f.name != "config.yml");
                assert_eq!(f.sha256.len(), 64);
                assert!(f.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
                assert!(f.size > 0 && f.size <= MAX_FILE_BYTES);
                // Every file URL is accepted by the download rules and stays on the host.
                let u = checked(&m.file_url(f), Some(&m.host())).expect("a registry URL passes");
                assert_eq!(u.host_str().map(str::to_ascii_lowercase), Some(m.host()));
            }
            assert!(cfg.lines().all(|l| !l.contains("..") && !l.contains('/')));
        }
    }
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(u) = checked(text, None) {
            assert_eq!(u.scheme(), "https");
            assert!(u.port().is_none() && u.username().is_empty() && u.password().is_none());
            assert!(matches!(u.host(), Some(url::Host::Domain(d)) if d.contains('.')));
        }
    }
});
