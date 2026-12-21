#![no_main]
//! Contact records, link cards and URL helpers of the corp backend: what a
//! service answer or a message names as a person, a link or a card.
use libfuzzer_sys::fuzz_target;
use serde_json::Value;
use std::collections::HashMap;
use whinchat_backend_corp::api::link_unfurl::{self, LinkApp};
use whinchat_backend_corp::api::{contacts, reader_text, url_preview};

fn json(v: &Value) {
    let list = v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
    let _ = contacts::from_service(&list);
    let _ = contacts::candidate_from(v);
    let _ = contacts::tagged_from(v);
    let _ = link_unfurl::link_handler(v);
    let _ = link_unfurl::index_from(&list);
    let app = LinkApp::default();
    let _ = link_unfurl::card_from_reply(v, &app, "https://example.invalid/x");
    let _ = link_unfurl::permission_from_reply(v, "auth", &app, "https://example.invalid/x");
    let _ = link_unfurl::find_app("https://example.invalid/x", &list, &HashMap::new(), &[]);
    let _ = url_preview::from_message(Some(v), "<a href=\"https://example.invalid/\">x</a>");
    let _ = reader_text::card_text("application/vnd.microsoft.card.adaptive", v);
    let _ = reader_text::reader_html(
        "<span itemtype=\"x\">a</span>",
        "RichText/Media_Card",
        &[("x".into(), v.clone())],
    );
}

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = serde_json::from_slice::<Value>(data) {
        json(&v);
    }
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    let (a, b) = whinchat_fuzz::split2(text);
    let _ = contacts::typed_number(text);
    let _ = link_unfurl::domain_usable(text);
    let _ = link_unfurl::domains_match(a, &[b.to_string(), text.to_string()]);
    let _ = link_unfurl::auth_state_value(text);
    let _ = link_unfurl::auth_state_shape(text);
    let _ = url_preview::excluded(text);
    let _ = url_preview::first_link(text);
    let _ = url_preview::unescape(text);
    let _ = url_preview::thumbnail_allowed(text);
    let _ = reader_text::reader_html(text, "RichText/Media_Card", &[]);
    let _ = reader_text::reader_html(text, "RichText/Html", &[]);
});
