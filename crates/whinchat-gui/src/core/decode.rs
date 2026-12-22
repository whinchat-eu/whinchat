//! The image decoder as the core sees it. Previews of attachments are images from
//! the network; the interface process never decodes them. They go to the decoder
//! process (`whinchat-decoder`, no network, no files, its own sandbox), which answers
//! a re-encoded PNG without metadata. This trait is the seam for tests and the demo.

use whinchat_ipc::decoder::{DecodeError, DecodedVoice, EncodedVoice, Refusal};
use whinchat_protocol::BoxFuture;

/// The largest side of a preview, in pixels.
pub const PREVIEW_SIDE: u32 = 320;

pub trait ImageDecoder: Send + Sync {
    /// A PNG that fits in `max_dim` x `max_dim`, or `None` when `bytes` are no
    /// image the decoder accepts (or it failed, or timed out).
    fn decode<'a>(&'a self, bytes: &'a [u8], max_dim: u32) -> BoxFuture<'a, Option<Vec<u8>>>;

    /// As [`decode`](Self::decode), with the reason of a failure (for the image viewer).
    fn decode_checked<'a>(
        &'a self,
        bytes: &'a [u8],
        max_dim: u32,
    ) -> BoxFuture<'a, Result<Vec<u8>, DecodeError>> {
        Box::pin(async move {
            self.decode(bytes, max_dim)
                .await
                .ok_or(DecodeError::Refused(Refusal::Malformed))
        })
    }

    /// A voice message (Opus in Ogg) as mono PCM, its length and waveform.
    fn decode_voice<'a>(
        &'a self,
        _bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<DecodedVoice, DecodeError>> {
        Box::pin(async { Err(DecodeError::Unavailable) })
    }

    /// A recording (mono PCM, 48 kHz, signed 16 bit little endian) as Opus in Ogg.
    fn encode_voice<'a>(
        &'a self,
        _pcm: &'a [u8],
    ) -> BoxFuture<'a, Result<EncodedVoice, DecodeError>> {
        Box::pin(async { Err(DecodeError::Unavailable) })
    }

    /// The text of the first QR code in a grey picture (`width * height` bytes) or, with a
    /// width of 0, in a picture file; `None` when there is no code (docs/keys-and-trust.md).
    fn scan_qr<'a>(
        &'a self,
        _width: u32,
        _height: u32,
        _bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<String>, DecodeError>> {
        Box::pin(async { Err(DecodeError::Unavailable) })
    }
}

/// The decoder process.
#[cfg(unix)]
pub struct ProcessDecoder(pub whinchat_ipc::decoder::Decoder);

#[cfg(unix)]
impl ImageDecoder for ProcessDecoder {
    fn decode<'a>(&'a self, bytes: &'a [u8], max_dim: u32) -> BoxFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            match self.0.decode_image(bytes, max_dim).await {
                Ok(i) => Some(i.png),
                Err(e) => {
                    super::crashreport::note_decoder(&e);
                    None
                }
            }
        })
    }

    fn decode_checked<'a>(
        &'a self,
        bytes: &'a [u8],
        max_dim: u32,
    ) -> BoxFuture<'a, Result<Vec<u8>, DecodeError>> {
        Box::pin(
            async move { Self::note(self.0.decode_image(bytes, max_dim).await).map(|i| i.png) },
        )
    }

    fn decode_voice<'a>(
        &'a self,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<DecodedVoice, DecodeError>> {
        Box::pin(async move { Self::note(self.0.decode_voice(bytes).await) })
    }

    fn encode_voice<'a>(
        &'a self,
        pcm: &'a [u8],
    ) -> BoxFuture<'a, Result<EncodedVoice, DecodeError>> {
        Box::pin(async move { Self::note(self.0.encode_voice(pcm).await) })
    }

    fn scan_qr<'a>(
        &'a self,
        width: u32,
        height: u32,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<String>, DecodeError>> {
        Box::pin(async move {
            Self::note(if width == 0 {
                self.0.scan_qr_image(bytes).await
            } else {
                self.0.scan_qr(width, height, bytes).await
            })
        })
    }
}

#[cfg(unix)]
impl ProcessDecoder {
    fn note<T>(r: Result<T, DecodeError>) -> Result<T, DecodeError> {
        if let Err(e) = &r {
            super::crashreport::note_decoder(e);
        }
        r
    }
}

/// Hands the bytes on unchanged. Only for the demo, whose backends draw the PNG
/// themselves; a run with a real account never gets this.
pub struct Passthrough;

impl ImageDecoder for Passthrough {
    fn decode<'a>(&'a self, bytes: &'a [u8], _max_dim: u32) -> BoxFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move { Some(bytes.to_vec()) })
    }

    /// The demo's "voice messages" are `DEMO` and raw PCM (mono, 24 kHz): no codec runs here.
    fn decode_voice<'a>(
        &'a self,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<DecodedVoice, DecodeError>> {
        Box::pin(async move {
            let pcm = bytes
                .strip_prefix(b"DEMO")
                .ok_or(DecodeError::Refused(Refusal::Unsupported))?;
            let pcm = &pcm[..pcm.len() & !1];
            let samples: Vec<i16> = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect();
            Ok(DecodedVoice {
                duration_ms: u32::try_from(samples.len() as u64 * 1000 / 24_000).unwrap_or(0),
                sample_rate: 24_000,
                pcm: pcm.to_vec(),
                peaks: super::voice::peaks_of(&samples, 48),
            })
        })
    }

    /// The demo keeps the recording as it is, behind the `OggS` the interface expects.
    fn encode_voice<'a>(
        &'a self,
        pcm: &'a [u8],
    ) -> BoxFuture<'a, Result<EncodedVoice, DecodeError>> {
        Box::pin(async move {
            let samples: Vec<i16> = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect();
            let mut ogg = b"OggS".to_vec();
            ogg.extend_from_slice(&pcm[..pcm.len().min(1024)]);
            Ok(EncodedVoice {
                ogg,
                duration_ms: u32::try_from(samples.len() as u64 * 1000 / 48_000).unwrap_or(0),
                peaks: super::voice::peaks_of(&samples, 48),
            })
        })
    }
}
