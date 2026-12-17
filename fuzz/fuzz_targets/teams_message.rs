#![no_main]
//! Teams message JSON into the model (`message_view` and what it calls),
//! also with the input as the `content` of a message of each kind.
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};
use whinchat_backend_corp::api::messages;

const KINDS: [&str; 8] = [
    "RichText/Html",
    "Text",
    "RichText",
    "RichText/Media_Card",
    "RichText/Media_CallRecording",
    "RichText/Media_GenericFile",
    "ThreadActivity/AddMember",
    "Event/Call",
];

fn view(m: &Value) {
    let _ = messages::message_view(m, "8:orgid:me", "Me");
    let _ = messages::edit_excluded(m);
    let _ = messages::announcement_from(m.get("properties"));
    let _ = messages::property_cards(m.get("properties"));
    let _ = messages::suggested_actions(m.get("properties"));
    let _ = messages::bot_kind_of(m.get("properties"));
    let _ = messages::on_behalf_of_name(m.get("properties"));
    let _ = messages::swift_cards(m);
    let _ = messages::bounded_card(m.clone());
    let _ = messages::odsl_arg(m, "x");
    let _ = messages::peer_horizon(
        &m.to_string(),
        "8:orgid:me",
        &["8:orgid:me".into(), "8:orgid:b".into()],
    );
    messages::fuzzing::json(m);
    let now = jiff::Timestamp::UNIX_EPOCH;
    let mut out: Vec<_> = messages::message_view(m, "8:orgid:me", "Me")
        .into_iter()
        .collect();
    messages::attach_recaps(std::slice::from_ref(m), &mut out, now);
    let _ = messages::recap_of_call(std::slice::from_ref(m), "call", now);
}

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = serde_json::from_slice::<Value>(data) {
        view(&v);
        let _ = messages::others_horizons(&v, "8:orgid:me", &["8:orgid:b".into()]);
        return;
    }
    let Some(content) = whinchat_fuzz::text(data) else {
        return;
    };
    // The first character picks the message type; the rest is the content.
    let Some(first) = content.chars().next() else {
        return;
    };
    let kind = KINDS[first as usize % KINDS.len()];
    let rest = &content[first.len_utf8()..];
    view(&json!({
        "id": "1", "messagetype": kind, "content": rest,
        "from": "https://x.invalid/v1/users/ME/contacts/8:orgid:other",
        "imdisplayname": "Other", "originalarrivaltime": "2026-01-01T00:00:00.000Z",
        "properties": {"mentions": rest, "links": rest, "cards": rest, "meeting": rest},
    }));
    let _ = messages::chat_event(kind, rest);
});
