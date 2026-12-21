//! The image decoder as the core sees it. Previews of attachments are images from
//! the network; the interface process never decodes them. They go to the decoder
//! process (`whinchat-decoder`, no network, no files, its own sandbox), which answers
//! a re-encoded PNG without metadata. This trait is the seam for tests and the demo.

use whinchat_protocol::BoxFuture;

/// The largest side of a preview, in pixels.
pub const PREVIEW_SIDE: u32 = 320;

pub trait ImageDecoder: Send + Sync {
    /// A PNG that fits in `max_dim` x `max_dim`, or `None` when `bytes` are no
    /// image the decoder accepts (or it failed, or timed out).
    fn decode<'a>(&'a self, bytes: &'a [u8], max_dim: u32) -> BoxFuture<'a, Option<Vec<u8>>>;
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
}

/// Hands the bytes on unchanged. Only for the demo, whose backends draw the PNG
/// themselves; a run with a real account never gets this.
pub struct Passthrough;

impl ImageDecoder for Passthrough {
    fn decode<'a>(&'a self, bytes: &'a [u8], _max_dim: u32) -> BoxFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move { Some(bytes.to_vec()) })
    }
}
