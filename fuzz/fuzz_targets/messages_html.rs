#![no_main]
//! The message body parsers of the corp backend that read HTML as text:
//! the message sanitiser, quotes, forwards, media and mention helpers.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_corp::api::{messages, reader_text};

fuzz_target!(|data: &[u8]| {
    let Some(html) = whinchat_fuzz::text(data) else {
        return;
    };
    let out = messages::sanitize_html(html);
    let lower = out.to_ascii_lowercase();
    assert!(
        !lower.contains("<script") && !lower.contains("<iframe"),
        "{out}"
    );
    let _ = messages::sanitize_html_marking(html, &["x".into()]);
    let _ = messages::sanitize_note_html(html);
    let _ = messages::split_quote(html);
    let _ = messages::split_forward(html, None);
    let _ = messages::quote_preview(html);
    let _ = messages::swift_payload(html);
    let _ = messages::chat_event("ThreadActivity/MemberJoined", html);
    let _ = messages::chat_event("ThreadActivity/TopicUpdate", html);
    let _ = messages::recording_event(html, jiff::Timestamp::UNIX_EPOCH);
    let _ = messages::custom_emoji_docs(html);
    let _ = messages::emoticon_ids(html);
    let _ = messages::big_emoticons(html);
    let _ = messages::ams_video_elements(html);
    let _ = messages::odsl_statements(html);
    let _ = messages::recording_seconds(html);
    let _ = messages::is_ams_url(html);
    let _ = messages::gif_picture_url(html);
    let _ = messages::meeting_policy_text(html);
    messages::fuzzing::html(html);
    let _ = reader_text::reader_html(html, "RichText/Media_Card", &[]);
});
