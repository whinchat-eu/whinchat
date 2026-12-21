#![no_main]
//! The address of a local model server (`Endpoint::parse`) and the address classes. What is
//! accepted is a loopback address, or (only with the LAN confirmation) a private one, or a name
//! that is checked again when it is resolved; a public address is never accepted, and nothing
//! the plugin provider's classifier calls public is local.
use std::net::IpAddr;

use libfuzzer_sys::fuzz_target;
use whinchat_ai::local::{Class, Endpoint, classify};
use whinchat_plugin_net::addr::is_public;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for lan in [false, true] {
        if let Ok(e) = Endpoint::parse(text, lan) {
            if let Some(ip) = e.literal {
                assert!(!is_public(ip));
                match classify(ip) {
                    Class::Loopback => {}
                    Class::Lan => assert!(lan),
                    Class::Refused => panic!("a refused address was accepted: {ip}"),
                }
            } else if !lan {
                assert!(e.host == "localhost" || e.host.ends_with(".localhost"));
            }
            let url = e.chat_url();
            assert!(url.ends_with("/v1/chat/completions"));
            assert!(url::Url::parse(&url).is_ok());
        }
    }
    if let Ok(ip) = text.trim().parse::<IpAddr>() {
        if is_public(ip) {
            assert_eq!(classify(ip), Class::Refused);
        }
    }
});
