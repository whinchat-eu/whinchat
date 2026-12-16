//! Image decoding with limits, and the re-encoded answer.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageError, Limits};
use whinchat_ipc::decoder::{
    DecodedImage, ImageFormat, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE,
    MAX_RESPONSE_BYTES, MAX_THUMBNAIL_SIDE, Refusal,
};

/// What the image crate may allocate while it decodes (the decoded RGBA image
/// of the largest allowed picture is 256 MiB).
const MAX_ALLOC: u64 = 512 * 1024 * 1024;

fn refusal(e: &ImageError) -> Refusal {
    match e {
        ImageError::Limits(_) => Refusal::TooLarge,
        ImageError::Unsupported(_) => Refusal::Unsupported,
        _ => Refusal::Malformed,
    }
}

pub fn decode(bytes: &[u8], max_dim: u32) -> Result<DecodedImage, Refusal> {
    if !(1..=MAX_THUMBNAIL_SIDE).contains(&max_dim) {
        return Err(Refusal::BadRequest);
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(Refusal::TooLarge);
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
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
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| refusal(&e))?;
    // Metadata is dropped by the re-encoding, so the camera's rotation is
    // applied here.
    img.apply_orientation(orientation);
    if img.width().max(img.height()) > max_dim {
        img = img.thumbnail(max_dim, max_dim);
    }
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
