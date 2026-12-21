#![no_main]
//! The network settings: a PEM file of certificate authorities, a proxy
//! address, an exception list and the options a host is started with.
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use whinchat_tls::netconf::{
    NetConf, check_no_proxy, check_proxy_url, fingerprint, parse_ca_pem,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(ders) = parse_ca_pem(data) {
        for d in &ders {
            let _ = fingerprint(d);
        }
    }
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    let (a, b) = whinchat_fuzz::split2(text);
    let _ = check_proxy_url(a, false);
    let _ = check_proxy_url(a, true);
    let _ = check_no_proxy(b);
    let mut options = BTreeMap::new();
    options.insert("proxy".to_string(), a.to_string());
    options.insert("no_proxy".to_string(), b.to_string());
    options.insert("proxy_auth".to_string(), "true".to_string());
    options.insert("extra_ca".to_string(), text.to_string());
    let conf = NetConf::from_options(&options);
    let _ = conf.env(Some(b));
    let _ = conf.proxy_port();
    let mut again = BTreeMap::new();
    conf.to_options(&mut again);
    assert_eq!(NetConf::from_options(&again).extra_roots, conf.extra_roots);
});
