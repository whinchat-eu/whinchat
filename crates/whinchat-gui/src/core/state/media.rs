//! What the interface knows about the media of the conversations: the full pictures of the
//! image viewer, the decoded voice messages, and the list of files of one conversation (the
//! gallery). Nothing here is stored: it all lives in memory and is dropped by the panic lock.
//!
//! The pictures are PNGs that the decoder process made (never the file as it came); the voice
//! clips are PCM that the decoder process made. Both are kept in small, bounded caches.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Msg, State, actions::kind_name};
use whinchat_protocol::AttachmentKind;

/// Full pictures kept, and the most bytes of their `data:` addresses.
const MAX_PICTURES: usize = 4;
const MAX_PICTURE_BYTES: usize = 96 * 1024 * 1024;
/// Decoded voice clips kept, and the most bytes of their PCM.
const MAX_CLIPS: usize = 6;
const MAX_CLIP_BYTES: usize = 64 * 1024 * 1024;

/// A decoded voice message: mono PCM at the playback rate, its length and its waveform.
#[derive(Debug, PartialEq, Eq)]
pub struct Clip {
    pub duration_ms: u32,
    pub sample_rate: u32,
    pub pcm: Vec<i16>,
    pub peaks: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Picture {
    Loading,
    /// `data:image/png;base64,...`, its width and height.
    Ready(Arc<str>, u32, u32),
    /// The text key (`viewer-error-...`) of the reason.
    Failed(&'static str),
}

#[derive(Debug, Clone)]
enum Voice {
    Loading,
    Ready(Arc<Clip>),
    Failed(&'static str),
}

#[derive(Default)]
pub struct MediaState {
    pictures: HashMap<String, Picture>,
    picture_order: VecDeque<String>,
    voices: HashMap<String, Voice>,
    voice_order: VecDeque<String>,
    /// Grows with every change, so a binding asks again.
    pub revision: u32,
}

impl MediaState {
    fn picture_bytes(&self) -> usize {
        self.pictures
            .values()
            .map(|p| {
                if let Picture::Ready(u, ..) = p {
                    u.len()
                } else {
                    0
                }
            })
            .sum()
    }

    fn clip_bytes(&self) -> usize {
        self.voices
            .values()
            .map(|v| {
                if let Voice::Ready(c) = v {
                    c.pcm.len() * 2
                } else {
                    0
                }
            })
            .sum()
    }
}

fn touch(order: &mut VecDeque<String>, key: &str) {
    order.retain(|k| k != key);
    order.push_back(key.to_string());
}

impl State {
    // ---- the viewer's pictures ----

    /// A picture is wanted. `false` when it is there or on its way; a failed one is tried
    /// again (the person asked again).
    pub fn picture_begin(&mut self, key: &str) -> bool {
        let m = &mut self.media;
        if let Some(Picture::Loading | Picture::Ready(..)) = m.pictures.get(key) {
            touch(&mut m.picture_order, key);
            return false;
        }
        m.pictures.insert(key.to_string(), Picture::Loading);
        touch(&mut m.picture_order, key);
        m.revision += 1;
        true
    }

    /// The decoder's answer: the PNG as a `data:` address with its size, or the reason.
    pub fn picture_done(&mut self, key: &str, result: Result<(String, u32, u32), &'static str>) {
        let m = &mut self.media;
        let Some(slot) = m.pictures.get_mut(key) else {
            return;
        };
        *slot = match result {
            Ok((url, w, h)) => Picture::Ready(url.into(), w, h),
            Err(reason) => Picture::Failed(reason),
        };
        while m.picture_order.len() > MAX_PICTURES || m.picture_bytes() > MAX_PICTURE_BYTES {
            let Some(old) = m.picture_order.pop_front() else {
                break;
            };
            if old == key {
                m.picture_order.push_back(old);
                break;
            }
            m.pictures.remove(&old);
        }
        m.revision += 1;
    }

    /// `{"state":"none|loading|ready|failed","w","h","reason"}` of a picture.
    pub fn picture_info(&self, key: &str) -> String {
        match self.media.pictures.get(key) {
            None => json!({"state": "none"}),
            Some(Picture::Loading) => json!({"state": "loading"}),
            Some(Picture::Ready(_, w, h)) => json!({"state": "ready", "w": w, "h": h}),
            Some(Picture::Failed(k)) => json!({"state": "failed", "reason": self.tr(k, None)}),
        }
        .to_string()
    }

    pub fn picture_url(&self, key: &str) -> String {
        match self.media.pictures.get(key) {
            Some(Picture::Ready(u, ..)) => u.to_string(),
            _ => String::new(),
        }
    }

    // ---- voice messages ----

    /// A voice message is wanted: `false` when it is there or on its way.
    pub fn voice_begin(&mut self, key: &str) -> bool {
        let m = &mut self.media;
        if matches!(m.voices.get(key), Some(Voice::Loading | Voice::Ready(_))) {
            touch(&mut m.voice_order, key);
            return false;
        }
        m.voices.insert(key.to_string(), Voice::Loading);
        touch(&mut m.voice_order, key);
        m.revision += 1;
        true
    }

    pub fn voice_done(&mut self, key: &str, result: Result<Clip, &'static str>) {
        let m = &mut self.media;
        let Some(slot) = m.voices.get_mut(key) else {
            return;
        };
        *slot = match result {
            Ok(c) => Voice::Ready(Arc::new(c)),
            Err(reason) => Voice::Failed(reason),
        };
        while m.voice_order.len() > MAX_CLIPS || m.clip_bytes() > MAX_CLIP_BYTES {
            let Some(old) = m.voice_order.pop_front() else {
                break;
            };
            if old == key {
                m.voice_order.push_back(old);
                break;
            }
            m.voices.remove(&old);
        }
        m.revision += 1;
    }

    pub fn voice_clip(&self, key: &str) -> Option<Arc<Clip>> {
        match self.media.voices.get(key) {
            Some(Voice::Ready(c)) => Some(c.clone()),
            _ => None,
        }
    }

    /// `{"state","durationMs","peaks":[..],"reason"}` of a voice message.
    pub fn voice_info(&self, key: &str) -> String {
        match self.media.voices.get(key) {
            None => json!({"state": "none"}),
            Some(Voice::Loading) => json!({"state": "loading"}),
            Some(Voice::Ready(c)) => {
                json!({"state": "ready", "durationMs": c.duration_ms, "peaks": c.peaks})
            }
            Some(Voice::Failed(k)) => json!({"state": "failed", "reason": self.tr(k, None)}),
        }
        .to_string()
    }

    pub fn media_revision(&self) -> u32 {
        self.media.revision
    }

    /// The panic lock and a removed account: pictures and clips are dropped.
    pub fn forget_media(&mut self, account: Option<&str>) {
        let m = &mut self.media;
        match account {
            None => {
                m.pictures.clear();
                m.picture_order.clear();
                m.voices.clear();
                m.voice_order.clear();
            }
            Some(a) => {
                let prefix = format!("{a}|");
                m.pictures.retain(|k, _| !k.starts_with(&prefix));
                m.picture_order.retain(|k| !k.starts_with(&prefix));
                m.voices.retain(|k, _| !k.starts_with(&prefix));
                m.voice_order.retain(|k| !k.starts_with(&prefix));
            }
        }
        m.revision += 1;
    }

    // ---- the files of one conversation ----

    /// The files of the shown history of a conversation, newest first, as
    /// `[{"messageId","attachmentId","name","size","mime","kind","voice","thumb","sender","sentAtMs",
    /// "fromMe"}]`. Only what is loaded is listed; nothing is stored for it.
    pub fn conversation_files_json(&self, key: &str, conversation: &str) -> String {
        let ck = super::conv_key(key, conversation);
        let list: &[Msg] = if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            &self.messages
        } else if let Some(p) = self.second.as_ref().filter(|p| p.sel.key == ck) {
            &p.messages
        } else {
            &[]
        };
        Value::Array(
            list.iter()
                .rev()
                .filter(|m| !m.deleted)
                .flat_map(|m| {
                    m.attachments.iter().map(move |a| {
                        json!({
                            "messageId": m.id,
                            "attachmentId": a.id.0,
                            "name": whinchat_protocol::sanitize_filename(&a.name),
                            "size": a.size.and_then(|s| i64::try_from(s).ok()).unwrap_or(-1),
                            "mime": a.mime,
                            "kind": kind_name(a.kind),
                            "voice": is_voice(a.kind, &a.mime, &a.name),
                            "thumb": a.thumbnail_available,
                            "sender": m.sender,
                            "sentAtMs": m.sent_at_ms,
                            "fromMe": m.from_me,
                        })
                    })
                })
                .collect(),
        )
        .to_string()
    }
}

/// Whether an attachment is a voice message: audio in an Ogg container, the kind every backend
/// delivers voice notes in (Matrix `m.audio` with the voice marker, Telegram voice notes).
#[must_use]
pub fn is_voice(kind: AttachmentKind, mime: &str, name: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    let ogg = m.starts_with("audio/ogg") || m.starts_with("audio/opus") || m == "application/ogg";
    let extension = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    kind == AttachmentKind::Audio && (ogg || matches!(extension.as_str(), "ogg" | "opus" | "oga"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(super::super::Init {
            backends: vec![crate::core::BackendInfo::of("corp")],
            store: crate::core::store::StoreData::default(),
            settings: &crate::core::settings::Settings::defaults(Some("en")),
            language: "en",
            theme: "system",
            accent: "",
            traffic: crate::core::traffic::TrafficLog::default(),
        })
    }

    fn clip(ms: u32) -> Clip {
        Clip {
            duration_ms: ms,
            sample_rate: 24_000,
            pcm: vec![0; 24 * ms as usize],
            peaks: vec![10, 20],
        }
    }

    fn png(len: usize) -> (String, u32, u32) {
        ("x".repeat(len), 4, 3)
    }

    #[test]
    fn a_picture_is_asked_for_once_and_a_failed_one_again() {
        let mut s = state();
        assert!(s.picture_begin("k"));
        assert!(!s.picture_begin("k"), "on its way");
        assert!(s.picture_info("k").contains("loading"));
        s.picture_done("k", Err("viewer-error-failed"));
        assert!(s.picture_info("k").contains("failed"));
        assert_eq!(s.picture_url("k"), "");
        assert!(s.picture_begin("k"), "the person asked again");
        s.picture_done("k", Ok(png(10)));
        assert!(!s.picture_begin("k"));
        assert!(s.picture_info("k").contains(r#""w":4"#));
        assert_eq!(s.picture_url("k"), "x".repeat(10));
        assert!(s.picture_info("other").contains("none"));
    }

    #[test]
    fn only_a_few_pictures_are_kept_and_the_oldest_goes_first() {
        let mut s = state();
        for i in 0..=MAX_PICTURES {
            let k = format!("k{i}");
            s.picture_begin(&k);
            s.picture_done(&k, Ok(png(10)));
        }
        assert!(s.picture_info("k0").contains("none"));
        assert!(s.picture_info("k1").contains("ready"));
        assert!(
            s.picture_info(&format!("k{MAX_PICTURES}"))
                .contains("ready")
        );
    }

    #[test]
    fn a_big_picture_pushes_older_ones_out_but_stays_itself() {
        let mut s = state();
        s.picture_begin("old");
        s.picture_done("old", Ok(png(1000)));
        s.picture_begin("big");
        s.picture_done("big", Ok(png(MAX_PICTURE_BYTES + 1)));
        assert!(s.picture_info("old").contains("none"));
        assert!(s.picture_info("big").contains("ready"));
    }

    #[test]
    fn a_clip_is_kept_for_the_player_and_the_cache_is_bounded() {
        let mut s = state();
        assert!(s.voice_begin("v"));
        assert!(!s.voice_begin("v"));
        assert!(s.voice_clip("v").is_none(), "not there yet");
        s.voice_done("v", Ok(clip(1000)));
        assert_eq!(s.voice_clip("v").unwrap().duration_ms, 1000);
        assert!(s.voice_info("v").contains(r#""durationMs":1000"#));
        for i in 0..MAX_CLIPS {
            let k = format!("c{i}");
            s.voice_begin(&k);
            s.voice_done(&k, Ok(clip(10)));
        }
        assert!(s.voice_clip("v").is_none(), "the oldest was dropped");
        assert!(s.voice_clip(&format!("c{}", MAX_CLIPS - 1)).is_some());
    }

    #[test]
    fn a_failed_clip_says_why() {
        let mut s = state();
        s.voice_begin("v");
        s.voice_done("v", Err("voice-error-bad"));
        assert!(s.voice_info("v").contains("failed"));
        assert!(s.voice_clip("v").is_none());
        assert!(s.voice_begin("v"), "tried again on a new click");
    }

    #[test]
    fn forgetting_drops_the_media_of_an_account_or_of_all() {
        let mut s = state();
        for k in ["a|c|m|1", "b|c|m|1"] {
            s.picture_begin(k);
            s.picture_done(k, Ok(png(10)));
            s.voice_begin(k);
            s.voice_done(k, Ok(clip(10)));
        }
        let before = s.media_revision();
        s.forget_media(Some("a"));
        assert!(s.picture_info("a|c|m|1").contains("none"));
        assert!(s.voice_clip("a|c|m|1").is_none());
        assert!(s.voice_clip("b|c|m|1").is_some());
        assert!(s.media_revision() > before);
        s.forget_media(None);
        assert!(s.picture_info("b|c|m|1").contains("none"));
        assert!(s.voice_clip("b|c|m|1").is_none());
    }

    #[test]
    fn voice_messages_are_audio_in_ogg_and_nothing_else() {
        use AttachmentKind::{Audio, Image, Other};
        assert!(is_voice(Audio, "audio/ogg", "x"));
        assert!(is_voice(Audio, "audio/ogg; codecs=opus", "x"));
        assert!(is_voice(Audio, "AUDIO/OPUS", "x"));
        assert!(is_voice(Audio, "application/ogg", "x"));
        assert!(is_voice(Audio, "", "note.OGG"));
        assert!(is_voice(Audio, "application/octet-stream", "note.opus"));
        assert!(!is_voice(Audio, "audio/mpeg", "song.mp3"));
        assert!(!is_voice(Audio, "audio/x-wav", "a.wav"));
        assert!(
            !is_voice(Image, "audio/ogg", "x.ogg"),
            "the kind decides first"
        );
        assert!(!is_voice(Other, "audio/ogg", "x.ogg"));
    }
}
