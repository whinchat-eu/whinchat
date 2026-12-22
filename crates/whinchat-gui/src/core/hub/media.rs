//! The hub's side of the media functions (`docs/media.md`): the image viewer, voice messages
//! and the file gallery of a conversation.
//!
//! Everything that is decoded goes to the decoder process; this file only fetches bytes (on a
//! call of the person, never by itself) and keeps what comes back. Nothing here logs names,
//! paths or content, and nothing is stored on disk.

use std::sync::Arc;

use futures::StreamExt;
use serde_json::json;
use whinchat_ipc::decoder::{
    DecodeError, MAX_IMAGE_BYTES, MAX_VOICE_BYTES, MAX_VOICE_SECONDS, Refusal,
};
use whinchat_protocol::attachment::MAX_ATTACHMENT_BYTES;
use whinchat_protocol::{
    AccountId, AttachmentId, AttachmentKind, AttachmentSource, AttachmentUpload, Backend,
    ConversationId, ErrorKind, MAX_INLINE_BYTES, VoiceMeta,
};

use super::Inner;
use super::messaging::attach_error;
use crate::core::attach::AttachError;
use crate::core::media::{MediaCommand, Pcm};
use crate::core::state::{Clip, State, file_key, is_voice};

/// The largest side of the picture the viewer gets, and the one it falls back to when that is
/// too large to hand over.
const VIEWER_SIDE: u32 = 3072;
const VIEWER_SIDE_SMALL: u32 = 1280;
/// The name of an outgoing voice message.
const VOICE_FILE_NAME: &str = "voice-message.ogg";
/// The most waveform values sent with a voice message.
const WAVEFORM_VALUES: usize = 64;

struct Target {
    instance: Arc<dyn Backend>,
    account: AccountId,
    conversation: ConversationId,
    caps: whinchat_protocol::Capabilities,
}

/// Why a fetch failed.
enum Fetch {
    TooLarge,
    Failed,
}

impl Inner {
    pub(super) fn media_command(self: &Arc<Self>, c: MediaCommand) {
        match c {
            MediaCommand::ViewImage {
                account,
                conversation,
                message,
                attachment,
            } => self.view_image(&account, &conversation, &message, &attachment),
            MediaCommand::LoadVoice {
                account,
                conversation,
                message,
                attachment,
            } => self.load_voice(&account, &conversation, &message, &attachment),
            MediaCommand::SendVoice {
                account,
                conversation,
                pcm,
            } => self.send_voice(&account, &conversation, pcm),
        }
    }

    fn media_target(&self, account: &str, conversation: &str) -> Option<Target> {
        let usable = self.read(|s| s.account_usable(account));
        let (instance, acct, caps) = (
            self.instance(account)?,
            self.read(|s| s.account_of(account))?,
            self.read(|s| s.caps_of(account))?,
        );
        usable.then(|| Target {
            instance,
            account: acct,
            conversation: ConversationId(conversation.to_string()),
            caps,
        })
    }

    /// Reads a whole attachment into memory, at most `limit` bytes.
    async fn fetch_all(t: &Target, id: &AttachmentId, limit: u64) -> Result<Vec<u8>, Fetch> {
        let mut stream = t
            .instance
            .fetch_attachment(&t.account, &t.conversation, id, limit)
            .await
            .map_err(|e| {
                if e.kind() == ErrorKind::InvalidInput {
                    Fetch::TooLarge
                } else {
                    Fetch::Failed
                }
            })?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Fetch::Failed)?;
            bytes.extend_from_slice(&chunk.data);
            if bytes.len() as u64 > limit {
                return Err(Fetch::TooLarge);
            }
        }
        Ok(bytes)
    }

    // ---- the image viewer ----

    fn view_image(self: &Arc<Self>, account: &str, conversation: &str, message: &str, att: &str) {
        let Some(t) = self.media_target(account, conversation) else {
            return;
        };
        let Some(file) = self.read(|s| s.attachment_of(account, conversation, message, att)) else {
            return;
        };
        if file.kind != AttachmentKind::Image {
            return;
        }
        let key = file_key(account, conversation, message, att);
        if !self.update(|s| s.picture_begin(&key)) {
            return;
        }
        let limit = t
            .caps
            .max_attachment_bytes
            .min(MAX_ATTACHMENT_BYTES)
            .min(MAX_IMAGE_BYTES as u64);
        let failed = |inner: &Arc<Self>, reason: &'static str| {
            inner.update(|s| s.picture_done(&key, Err(reason)));
        };
        if !t.caps.attachments || limit == 0 {
            return failed(self, "viewer-error-off");
        }
        if file.size.is_some_and(|s| s > limit) {
            return failed(self, "viewer-error-too-large");
        }
        let Some(decoder) = self.decoder.clone() else {
            return failed(self, "viewer-error-unavailable");
        };
        let inner = self.clone();
        self.spawn(async move {
            // A few pictures at a time, with the previews.
            let _permit = inner.previews.acquire().await;
            let outcome = async {
                let bytes = Self::fetch_all(&t, &file.id, limit)
                    .await
                    .map_err(|e| match e {
                        Fetch::TooLarge => "viewer-error-too-large",
                        Fetch::Failed => "viewer-error-fetch",
                    })?;
                // A picture whose PNG is too large for the pipe is made smaller.
                let mut last = DecodeError::Refused(Refusal::Malformed);
                for side in [VIEWER_SIDE, VIEWER_SIDE_SMALL] {
                    match decoder.decode_checked(&bytes, side).await {
                        Ok(png) => return picture_of(png).ok_or("viewer-error-failed"),
                        Err(e @ DecodeError::Refused(Refusal::TooLarge)) => last = e,
                        Err(e) => {
                            last = e;
                            break;
                        }
                    }
                }
                Err(viewer_reason(last))
            }
            .await;
            inner.update(|s| s.picture_done(&key, outcome));
        });
    }

    // ---- voice messages ----

    fn load_voice(self: &Arc<Self>, account: &str, conversation: &str, message: &str, att: &str) {
        let Some(t) = self.media_target(account, conversation) else {
            return;
        };
        let Some(file) = self.read(|s| s.attachment_of(account, conversation, message, att)) else {
            return;
        };
        if !is_voice(file.kind, &file.mime, &file.name) {
            return;
        }
        let key = file_key(account, conversation, message, att);
        if !self.update(|s| s.voice_begin(&key)) {
            return;
        }
        let limit = t
            .caps
            .max_attachment_bytes
            .min(MAX_ATTACHMENT_BYTES)
            .min(MAX_VOICE_BYTES as u64);
        let failed = |inner: &Arc<Self>, reason: &'static str| {
            inner.update(|s| s.voice_done(&key, Err(reason)));
        };
        if !t.caps.attachments || limit == 0 {
            return failed(self, "voice-error-off");
        }
        if file.size.is_some_and(|s| s > limit) {
            return failed(self, "voice-error-too-long");
        }
        let Some(decoder) = self.decoder.clone() else {
            return failed(self, "voice-error-unavailable");
        };
        let inner = self.clone();
        self.spawn(async move {
            let _permit = inner.previews.acquire().await;
            let outcome = async {
                let bytes = Self::fetch_all(&t, &file.id, limit)
                    .await
                    .map_err(|e| match e {
                        Fetch::TooLarge => "voice-error-too-long",
                        Fetch::Failed => "voice-error-fetch",
                    })?;
                let v = decoder.decode_voice(&bytes).await.map_err(voice_reason)?;
                Ok(Clip {
                    duration_ms: v.duration_ms,
                    sample_rate: v.sample_rate,
                    pcm: v
                        .pcm
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| i16::from_le_bytes(*b))
                        .collect(),
                    peaks: v.peaks,
                })
            }
            .await;
            inner.update(|s| s.voice_done(&key, outcome));
        });
    }

    /// Encodes the recording and sends it as a voice message (or as a plain audio file where the
    /// backend has no voice messages). The recording lives in memory only.
    fn send_voice(self: &Arc<Self>, account: &str, conversation: &str, pcm: Pcm) {
        let Some(t) = self.media_target(account, conversation) else {
            return;
        };
        // The microphone button is hidden without the capability; a script gets nothing either.
        if !t.caps.voice_messages || !t.caps.attachments {
            return self.update(|s| s.set_error_key("voice-error-off"));
        }
        // Files are not encrypted by OpenPGP here: not sent in a conversation that is meant to be.
        let key = crate::core::state::conv_key(account, conversation);
        if !self.sends_plain(&key) {
            let reason = self.refusal(&key, "error-pgp-files");
            return self.update(|s| s.set_error_key(reason));
        }
        let Some(decoder) = self.decoder.clone() else {
            return self.update(|s| s.set_error_key("voice-error-unavailable"));
        };
        let id = self.update(|s| s.begin_upload(account, conversation, VOICE_FILE_NAME, 0));
        let inner = self.clone();
        let handle = self.spawn({
            let inner = inner.clone();
            async move {
                let outcome = async {
                    let encoded = decoder
                        .encode_voice(&pcm.0)
                        .await
                        .map_err(|_| ("voice-error-encode", json!({})))?;
                    drop(pcm);
                    let size = encoded.ogg.len();
                    if size > MAX_INLINE_BYTES {
                        return Err(("voice-error-too-long", json!({})));
                    }
                    inner.update(|s| s.transfer_total(id, size as u64));
                    let waveform = encoded
                        .peaks
                        .iter()
                        .copied()
                        .take(WAVEFORM_VALUES)
                        .collect();
                    let upload = AttachmentUpload {
                        voice: Some(VoiceMeta {
                            duration_ms: encoded.duration_ms,
                            waveform,
                        }),
                        name: VOICE_FILE_NAME.to_string(),
                        mime: "audio/ogg".to_string(),
                        size: size as u64,
                        bytes_source: AttachmentSource::Inline(encoded.ogg),
                    };
                    t.instance
                        .send_attachment(&t.account, &t.conversation, &upload)
                        .await
                        .map_err(|e| attach_error(&AttachError::Backend(e.kind()), true))?;
                    Ok(String::new())
                }
                .await;
                inner.update(|s| s.finish_transfer(id, outcome));
                super::lock(&inner.tasks).transfers.remove(&id);
            }
        });
        super::lock(&inner.tasks).transfers.insert(id, handle);
    }
}

/// The picture the decoder made, with its size from the PNG header.
fn picture_of(png: Vec<u8>) -> Option<(String, u32, u32)> {
    use base64::Engine as _;
    let dim = |at: usize| {
        png.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_be_bytes)
    };
    let (w, h) = (dim(16)?, dim(20)?);
    if png.get(12..16) != Some(b"IHDR") || w == 0 || h == 0 {
        return None;
    }
    Some((
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ),
        w,
        h,
    ))
}

fn viewer_reason(e: DecodeError) -> &'static str {
    match e {
        DecodeError::Refused(Refusal::TooLarge) => "viewer-error-too-large",
        DecodeError::Refused(Refusal::Unsupported) => "viewer-error-unsupported",
        DecodeError::Unavailable => "viewer-error-unavailable",
        _ => "viewer-error-failed",
    }
}

fn voice_reason(e: DecodeError) -> &'static str {
    match e {
        DecodeError::Refused(Refusal::TooLarge) => "voice-error-too-long",
        DecodeError::Refused(Refusal::Unsupported) => "voice-error-unsupported",
        DecodeError::Unavailable => "voice-error-unavailable",
        _ => "voice-error-bad",
    }
}

impl super::Core {
    pub fn media(&self, c: MediaCommand) {
        self.inner.dispatch(crate::core::Command::Media(c));
    }

    /// Grows with every change of the viewer's pictures and the voice clips.
    pub fn media_revision(&self) -> u32 {
        self.inner.read(State::media_revision)
    }

    /// `{"state","w","h","reason"}` of a picture, see `State::picture_info`.
    pub fn picture_info(&self, key: &str) -> String {
        self.inner.read(|s| s.picture_info(key))
    }

    /// The `data:` address of a picture for the viewer, `""` while it is not there.
    pub fn picture_url(&self, key: &str) -> String {
        self.inner.read(|s| s.picture_url(key))
    }

    pub fn voice_info(&self, key: &str) -> String {
        self.inner.read(|s| s.voice_info(key))
    }

    /// The decoded clip of a voice message, for the player.
    pub fn voice_clip(&self, key: &str) -> Option<Arc<Clip>> {
        self.inner.read(|s| s.voice_clip(key))
    }

    /// The files of the shown history of a conversation, newest first.
    pub fn conversation_files(&self, account: &str, conversation: &str) -> String {
        self.inner
            .read(|s| s.conversation_files_json(account, conversation))
    }

    /// Whether the backend of the account has voice messages (the record button needs it).
    pub fn voice_messages_allowed(&self, account: &str) -> bool {
        self.inner
            .read(|s| s.caps_of(account))
            .is_some_and(|c| c.voice_messages && c.attachments)
    }

    /// The longest voice message in seconds.
    #[must_use]
    pub fn max_voice_seconds() -> u32 {
        MAX_VOICE_SECONDS
    }
}
