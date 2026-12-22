//! Image decoding with limits, and the re-encoded answer.

use std::borrow::Cow;
use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageError, Limits};
use whinchat_ipc::decoder::{
    DecodedImage, ImageFormat, MAX_DECODED_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS,
    MAX_IMAGE_SIDE, MAX_RESPONSE_BYTES, MAX_THUMBNAIL_SIDE, Refusal,
};

/// What the image crate may allocate while it decodes: the decoded picture (at most
/// `MAX_DECODED_BYTES`) and the library's own buffers, with room to spare. The process
/// has `RLIMIT_AS` as the last line (see `Profile::decoder`).
const MAX_ALLOC: u64 = MAX_DECODED_BYTES + 128 * 1024 * 1024;

fn refusal(e: &ImageError) -> Refusal {
    match e {
        ImageError::Limits(_) => Refusal::TooLarge,
        ImageError::Unsupported(_) => Refusal::Unsupported,
        _ => Refusal::Malformed,
    }
}

pub fn decode(bytes: &[u8], max_dim: u32) -> Result<DecodedImage, Refusal> {
    let (img, format, sw, sh) = open(bytes, max_dim)?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(rgba.as_raw(), w, h, ExtendedColorType::Rgba8)
        .map_err(|_| Refusal::Malformed)?;
    if png.len() > MAX_RESPONSE_BYTES - 1024 * 1024 {
        // Ask for a smaller `max_dim`.
        return Err(Refusal::TooLarge);
    }
    Ok(DecodedImage {
        format,
        source_width: sw,
        source_height: sh,
        width: w,
        height: h,
        png,
    })
}

/// The picture in `bytes`, at most `max_dim` x `max_dim`, upright, with its format and its
/// size in the file. All the bounds of the decoder apply.
pub fn open(bytes: &[u8], max_dim: u32) -> Result<(DynamicImage, ImageFormat, u32, u32), Refusal> {
    if !(1..=MAX_THUMBNAIL_SIDE).contains(&max_dim) {
        return Err(Refusal::BadRequest);
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(Refusal::TooLarge);
    }
    // A PNG is cut down to its critical chunks first: the compressed text, profile and
    // animation chunks cannot inflate here (see `png_filter`).
    let bytes: Cow<[u8]> = if bytes.starts_with(b"\x89PNG") {
        Cow::Owned(crate::png_filter::filter(bytes)?)
    } else {
        Cow::Borrowed(bytes)
    };
    let mut reader = image::ImageReader::new(Cursor::new(&*bytes))
        .with_guessed_format()
        .map_err(|_| Refusal::Malformed)?;
    let format = match reader.format() {
        Some(image::ImageFormat::Png) => ImageFormat::Png,
        Some(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
        Some(image::ImageFormat::Gif) => ImageFormat::Gif,
        Some(image::ImageFormat::WebP) => ImageFormat::WebP,
        _ => return Err(Refusal::Unsupported),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| refusal(&e))?;
    // The size is known from the header: refuse before any pixel is made.
    let (sw, sh) = decoder.dimensions();
    if sw == 0 || sh == 0 || u64::from(sw) * u64::from(sh) > MAX_IMAGE_PIXELS {
        return Err(Refusal::TooLarge);
    }
    // The decoded size in bytes (with the colour depth), before a buffer of it is made:
    // 16 bits per channel doubles it.
    if decoder.total_bytes() > MAX_DECODED_BYTES {
        return Err(Refusal::TooLarge);
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| refusal(&e))?;
    // Make it small first, so the later steps (rotation, conversion to RGBA) work on the
    // thumbnail and not on a copy of the full picture. The target is a square, so the
    // rotation can come after.
    if img.width().max(img.height()) > max_dim {
        img = img.thumbnail(max_dim, max_dim);
    }
    // Metadata is dropped by the re-encoding, so the camera's rotation is
    // applied here.
    img.apply_orientation(orientation);
    Ok((img, format, sw, sh))
}
