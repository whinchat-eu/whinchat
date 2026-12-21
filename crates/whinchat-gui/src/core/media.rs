//! Media actions of the interface: the image viewer, voice messages and the file gallery of a
//! conversation (see `docs/media.md`). The commands here are the whole input of the hub's side
//! (`hub/media.rs`); the pictures and clips they produce are kept by `state/media.rs`.

/// Recorded PCM on its way to the encoder: little endian signed 16 bit, mono, 48 kHz. It prints
/// as its length only.
#[derive(Clone, PartialEq, Eq)]
pub struct Pcm(pub Vec<u8>);

impl std::fmt::Debug for Pcm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pcm({} bytes)", self.0.len())
    }
}

/// A user action on media. Ids are the ones the models hand out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCommand {
    /// Fetches the picture, has the decoder process make a PNG of it and keeps it for the
    /// viewer. Nothing is fetched before this call.
    ViewImage {
        account: String,
        conversation: String,
        message: String,
        attachment: String,
    },
    /// Fetches a voice message and has the decoder process turn it into PCM for the player.
    LoadVoice {
        account: String,
        conversation: String,
        message: String,
        attachment: String,
    },
    /// Encodes a recording in the decoder process and sends it as a voice message.
    SendVoice {
        account: String,
        conversation: String,
        pcm: Pcm,
    },
}
