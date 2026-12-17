#![no_main]
//! What the connection guard and the token hosts decide from an address:
//! the connector's printed target, URLs, schemes and hosts, the data sheet's
//! host patterns and the redirect rules.
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;
use whinchat_backend_corp::auth::token_hosts::{self, Audience};
use whinchat_backend_corp::{datasheet, net, security, traffic::TrafficLog};
use whinchat_protocol::DataSheet;

fn guard() -> &'static security::Guard {
    static G: OnceLock<security::Guard> = OnceLock::new();
    G.get_or_init(|| security::Guard::new(datasheet::corp_sheet(), TrafficLog::new()))
}

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    let (a, b) = whinchat_fuzz::split2(text);
    net::fuzzing::target(text);
    net::fuzzing::url(text);
    if let Ok(ip) = text.trim().parse() {
        net::fuzzing::ip(ip);
    }
    // A host that passes the guard is one the data sheet lists.
    let _ = guard().check_target(a, b);
    let _ = datasheet::flow_of(guard().sheet(), text);
    let _: &DataSheet = guard().sheet();
    for audience in [Audience::Teams, Audience::Graph] {
        let _ = token_hosts::allowed(text, audience);
        let _ = token_hosts::ensure(text, audience);
        let _ = token_hosts::service_url(a, audience, &[b, "x/y"], &[(b, a)]);
    }
    let _ = token_hosts::sharepoint_origin(text);
    let _ = token_hosts::ensure_sharepoint(text);
    let _ = token_hosts::redirect_allowed(text);
    let _ = token_hosts::redirect_followed(text, a, b);
    let _ = token_hosts::loop_clipboard_allowed(text);
});
