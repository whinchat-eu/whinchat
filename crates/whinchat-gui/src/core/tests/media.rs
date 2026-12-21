//! The image viewer, the voice messages and the file gallery through the hub: nothing is fetched
//! before the person asks, every picture and sound goes through the decoder, limits and
//! capabilities are kept, and the panic lock drops it all. Fake backends and the decoder
//! stand-in only; nothing is played or recorded.

use super::*;
use crate::core::decode::Passthrough;
use crate::core::media::{MediaCommand, Pcm};
use whinchat_protocol::{Attachment, AttachmentId, AttachmentKind};

const ACCT: &str = "corp:p1";

fn caps(voice: bool) -> Capabilities {
    Capabilities {
        voice_messages: voice,
        max_attachment_bytes: 8 * 1024 * 1024,
        ..all_caps()
    }
}

fn att(id: &str, name: &str, mime: &str, kind: AttachmentKind, size: u64) -> Attachment {
    Attachment {
        id: AttachmentId(id.into()),
        name: name.into(),
        mime: mime.into(),
        size: Some(size),
        kind,
        thumbnail_available: false,
    }
}

/// A PNG header of the given size: all the hub reads of what the decoder returned.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v
}

/// The decoder stand-in's "voice message": `DEMO` and one second of PCM at 24 kHz.
fn voice_bytes() -> Vec<u8> {
    let mut v = b"DEMO".to_vec();
    for i in 0..24_000i32 {
        let s = ((i % 100) * 100 - 5000) as i16;
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// c1 holds one message with a picture, a picture that is too large, two voice messages, a
/// document and a PDF named like a voice message.
fn factory(voice: bool) -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1"]);
    *f.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        *f.caps.lock().unwrap() = caps(voice);
        let mut m = msg("c1", "m3", "files", false, 30);
        m.attachment_info = vec![
            att("i1", "pic.png", "image/png", AttachmentKind::Image, 5_000),
            att(
                "i2",
                "huge.png",
                "image/png",
                AttachmentKind::Image,
                64 * 1024 * 1024,
            ),
            att("v1", "note.ogg", "audio/ogg", AttachmentKind::Audio, 20_000),
            att("v2", "bad.ogg", "audio/ogg", AttachmentKind::Audio, 100),
            att("d1", "doc.txt", "text/plain", AttachmentKind::Document, 10),
            att("m1", "song.mp3", "audio/mpeg", AttachmentKind::Audio, 10),
        ];
        m.attachments = m.attachment_info.iter().map(|a| a.name.clone()).collect();
        f.history.lock().unwrap().get_mut("c1").unwrap().push(m);
        let mut files = f.files.lock().unwrap();
        files.insert("i1".into(), png(40, 30));
        files.insert("v1".into(), voice_bytes());
        files.insert("v2".into(), b"not a voice message".to_vec());
        files.insert("d1".into(), b"text".to_vec());
        files.insert("m1".into(), voice_bytes());
    }));
    f
}

fn with_decoder(cfg: &mut CoreConfig, _: &std::path::Path) {
    cfg.decoder = Some(Arc::new(Passthrough));
}

async fn open(h: &Harness) -> Arc<Fake> {
    h.ready(&["p1"]).await;
    let f = h.factory.fake("p1");
    h.select(ACCT, "c1");
    until_ok("history", || h.core.message_rows().len() == 3).await;
    f
}

fn key(att: &str) -> String {
    crate::core::state::file_key(ACCT, "c1", "m3", att)
}

fn view(att: &str) -> Command {
    Command::Media(MediaCommand::ViewImage {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m3".into(),
        attachment: att.into(),
    })
}

fn load(att: &str) -> Command {
    Command::Media(MediaCommand::LoadVoice {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m3".into(),
        attachment: att.into(),
    })
}

fn fetches(f: &Fake) -> usize {
    f.calls().iter().filter(|c| c.starts_with("fetch")).count()
}

fn info(h: &Harness, k: &str) -> serde_json::Value {
    serde_json::from_str(&h.core.picture_info(k)).unwrap()
}

fn voice_info(h: &Harness, k: &str) -> serde_json::Value {
    serde_json::from_str(&h.core.voice_info(k)).unwrap()
}

// ---- the viewer

#[tokio::test]
async fn a_picture_is_fetched_and_decoded_only_when_the_viewer_asks_and_only_once() {
    let h = start_with("media-view", &factory(false), with_decoder);
    let f = open(&h).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fetches(&f), 0, "showing the message fetched nothing");
    h.send(view("i1"));
    h.send(view("i1"));
    until_ok("ready", || info(&h, &key("i1"))["state"] == "ready").await;
    let i = info(&h, &key("i1"));
    assert_eq!((i["w"].as_u64(), i["h"].as_u64()), (Some(40), Some(30)));
    assert!(
        h.core
            .picture_url(&key("i1"))
            .starts_with("data:image/png;base64,")
    );
    h.send(view("i1"));
    h.idle().await;
    assert_eq!(fetches(&f), 1, "the second and third ask came from memory");
}

#[tokio::test]
async fn the_viewer_refuses_what_is_not_a_picture_or_too_large_and_fetches_nothing() {
    let h = start_with("media-viewno", &factory(false), with_decoder);
    let f = open(&h).await;
    h.send(view("d1"));
    h.send(view("nope"));
    h.send(view("i2"));
    until_ok("refused", || info(&h, &key("i2"))["state"] == "failed").await;
    assert_eq!(info(&h, &key("i2"))["reason"], "the picture is too large");
    assert_eq!(info(&h, &key("d1"))["state"], "none");
    assert_eq!(info(&h, &key("nope"))["state"], "none");
    assert_eq!(fetches(&f), 0);
}

#[tokio::test]
async fn a_picture_the_decoder_cannot_make_says_why_and_nothing_is_decoded_in_the_gui() {
    // No decoder process: the interface never decodes a picture itself.
    let h = start("media-nodecoder", &factory(false));
    let f = open(&h).await;
    h.send(view("i1"));
    until_ok("failed", || info(&h, &key("i1"))["state"] == "failed").await;
    assert_eq!(
        info(&h, &key("i1"))["reason"],
        "the decoder is not available"
    );
    assert_eq!(fetches(&f), 0);
}

#[tokio::test]
async fn the_viewer_is_off_for_a_backend_without_files() {
    let h = start_with(
        "media-viewcaps",
        &{
            let f = factory(false);
            let setup = f.setup.lock().unwrap().take().unwrap();
            *f.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
                setup(f);
                let mut c = f.caps.lock().unwrap();
                c.attachments = false;
                c.max_attachment_bytes = 0;
            }));
            f
        },
        with_decoder,
    );
    let f = open(&h).await;
    h.send(view("i1"));
    until_ok("failed", || info(&h, &key("i1"))["state"] == "failed").await;
    assert_eq!(
        info(&h, &key("i1"))["reason"],
        "files are not available for this account"
    );
    assert_eq!(fetches(&f), 0);
}

// ---- playing

#[tokio::test]
async fn a_voice_message_is_fetched_when_asked_and_becomes_a_clip_with_a_waveform() {
    let h = start_with("media-voice", &factory(true), with_decoder);
    let f = open(&h).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fetches(&f), 0);
    h.send(load("v1"));
    until_ok("ready", || voice_info(&h, &key("v1"))["state"] == "ready").await;
    let i = voice_info(&h, &key("v1"));
    assert_eq!(i["durationMs"], 1000);
    assert!(!i["peaks"].as_array().unwrap().is_empty());
    let clip = h.core.voice_clip(&key("v1")).unwrap();
    assert_eq!(clip.sample_rate, 24_000);
    assert_eq!(clip.pcm.len(), 24_000);
    assert!(h.core.voice_clip(&key("v2")).is_none());
}

#[tokio::test]
async fn a_damaged_voice_message_a_plain_audio_file_and_a_document_are_not_played() {
    let h = start_with("media-voicebad", &factory(true), with_decoder);
    let f = open(&h).await;
    h.send(load("v2"));
    h.send(load("m1"));
    h.send(load("d1"));
    until_ok("failed", || voice_info(&h, &key("v2"))["state"] == "failed").await;
    assert_eq!(
        voice_info(&h, &key("v2"))["reason"],
        "This audio format is not supported. Only Opus in Ogg can be played."
    );
    assert!(h.core.voice_clip(&key("v2")).is_none());
    // An mp3 and a text are no voice messages: they are not even fetched.
    assert_eq!(voice_info(&h, &key("m1"))["state"], "none");
    assert_eq!(voice_info(&h, &key("d1"))["state"], "none");
    assert_eq!(fetches(&f), 1);
}

#[tokio::test]
async fn the_panic_lock_drops_pictures_and_clips() {
    let h = start_with("media-lock", &factory(true), with_decoder);
    let _f = open(&h).await;
    h.send(view("i1"));
    h.send(load("v1"));
    until_ok("both", || {
        info(&h, &key("i1"))["state"] == "ready" && voice_info(&h, &key("v1"))["state"] == "ready"
    })
    .await;
    let before = h.core.media_revision();
    h.core.panic_lock();
    assert_eq!(info(&h, &key("i1"))["state"], "none");
    assert_eq!(h.core.picture_url(&key("i1")), "");
    assert!(h.core.voice_clip(&key("v1")).is_none());
    assert!(h.core.media_revision() > before);
}

// ---- the files of the conversation

#[tokio::test]
async fn the_files_of_the_shown_history_are_listed_newest_first_without_deleted_messages() {
    let h = start_with("media-files", &factory(true), with_decoder);
    let _f = open(&h).await;
    let list: serde_json::Value =
        serde_json::from_str(&h.core.conversation_files(ACCT, "c1")).unwrap();
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "pic.png", "huge.png", "note.ogg", "bad.ogg", "doc.txt", "song.mp3"
        ]
    );
    let by = |n: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by("note.ogg")["voice"], true);
    assert_eq!(by("song.mp3")["voice"], false);
    assert_eq!(by("pic.png")["kind"], "image");
    assert_eq!(by("pic.png")["messageId"], "m3");
    assert_eq!(h.core.conversation_files(ACCT, "other"), "[]");
}

// ---- recording and sending

fn recording(samples: usize) -> Pcm {
    let mut v = Vec::with_capacity(samples * 2);
    for i in 0..samples {
        v.extend_from_slice(&((i % 200) as i16 * 50 - 5000).to_le_bytes());
    }
    Pcm(v)
}

fn send_voice(pcm: Pcm) -> Command {
    Command::Media(MediaCommand::SendVoice {
        account: ACCT.into(),
        conversation: "c1".into(),
        pcm,
    })
}

#[tokio::test]
async fn a_recording_is_encoded_and_sent_inline_with_its_length_and_waveform() {
    let h = start_with("media-send", &factory(true), with_decoder);
    let f = open(&h).await;
    assert!(h.core.voice_messages_allowed(ACCT));
    h.send(send_voice(recording(48_000)));
    until_ok("sent", || f.uploads.lock().unwrap().len() == 1).await;
    let up = f.uploads.lock().unwrap().clone();
    assert_eq!(up[0].0, "voice-message.ogg");
    assert!(
        up[0].2,
        "a recording never touches the disk: it goes inline"
    );
    let v = f.voices.lock().unwrap().clone();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].0, "audio/ogg");
    assert_eq!(v[0].1.duration_ms, 1000);
    assert!(!v[0].1.waveform.is_empty() && v[0].1.waveform.len() <= 64);
    until_ok("done", || {
        let t: serde_json::Value =
            serde_json::from_str(&h.core.messaging_view().transfers_json).unwrap();
        t[0]["state"] == "done"
    })
    .await;
}

#[tokio::test]
async fn nothing_is_sent_without_the_capability_or_a_decoder() {
    let h = start_with("media-sendoff", &factory(false), with_decoder);
    let f = open(&h).await;
    assert!(!h.core.voice_messages_allowed(ACCT));
    h.send(send_voice(recording(48_000)));
    h.idle().await;
    assert!(f.uploads.lock().unwrap().is_empty());
    assert_eq!(h.core.messaging_view().transfers_json, "[]");

    let h = start("media-sendnodec", &factory(true));
    let f = open(&h).await;
    h.send(send_voice(recording(48_000)));
    h.idle().await;
    assert!(f.uploads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_backend_that_refuses_the_voice_message_shows_the_transfer_as_failed() {
    let h = start_with("media-sendfail", &factory(true), with_decoder);
    let f = open(&h).await;
    *f.action_error.lock().unwrap() = Some(ErrorKind::Network);
    h.send(send_voice(recording(48_000)));
    until_ok("failed", || {
        let t: serde_json::Value =
            serde_json::from_str(&h.core.messaging_view().transfers_json).unwrap();
        t[0]["state"] == "failed"
    })
    .await;
}
