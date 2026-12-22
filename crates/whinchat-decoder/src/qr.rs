//! QR codes: a grey picture (a frame of the camera of the scan dialog) or a picture file in, the
//! text of the first code out. The pictures and the codes are untrusted; the reader is `rqrr`
//! (pure Rust). Bounds: the picture sizes of `whinchat_ipc::decoder` (a file is made at most
//! [`FILE_SIDE`] pixels a side first), at most [`MAX_GRIDS`] candidate codes are read, and the
//! text is at most `MAX_QR_TEXT_BYTES` of UTF-8 without control characters. Anything else is
//! "no code", never a cut text.

use whinchat_ipc::decoder::{MAX_QR_PIXELS, MAX_QR_TEXT_BYTES, Refusal, qr_size_ok, qr_text_ok};

/// A picture file is made this small before it is searched (a code on a screenshot or a photo
/// still has modules of a few pixels). A square of it fits the pixel bound of a frame.
pub const FILE_SIDE: u32 = 1440;
const _: () = assert!((FILE_SIDE as usize) * (FILE_SIDE as usize) <= MAX_QR_PIXELS);
/// At most this many candidate codes of one picture are decoded (each costs time).
pub const MAX_GRIDS: usize = 8;

/// The text of the first code in a grey picture (one byte per pixel, row after row).
///
/// # Errors
/// [`Refusal::BadRequest`] when the sides and the length do not match or are too large.
pub fn scan_grey(width: u32, height: u32, grey: &[u8]) -> Result<Option<String>, Refusal> {
    if !qr_size_ok(width, height, grey.len()) {
        return Err(Refusal::BadRequest);
    }
    let w = width as usize;
    let mut img =
        rqrr::PreparedImage::prepare_from_greyscale(w, height as usize, |x, y| grey[y * w + x]);
    for grid in img.detect_grids().into_iter().take(MAX_GRIDS) {
        let mut out = Vec::new();
        // A grid that does not decode is skipped; the bytes are checked before they are text.
        if grid.decode_to(&mut out).is_ok()
            && out.len() <= MAX_QR_TEXT_BYTES
            && let Ok(text) = String::from_utf8(out)
            && qr_text_ok(&text)
        {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

/// The text of the first code in a picture file (PNG, JPEG, GIF, WebP).
///
/// # Errors
/// What [`crate::image_ops::open`] refuses.
pub fn scan_file(bytes: &[u8]) -> Result<Option<String>, Refusal> {
    let (img, ..) = crate::image_ops::open(bytes, FILE_SIDE)?;
    let grey = img.to_luma8();
    let (w, h) = grey.dimensions();
    scan_grey(w, h, grey.as_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code of `text`, `scale` pixels a module, with a quiet zone of four modules.
    fn picture(text: &str, scale: usize) -> (u32, u32, Vec<u8>) {
        let code = qrcode::QrCode::new(text.as_bytes()).unwrap();
        let n = code.width();
        let side = (n + 8) * scale;
        let colors = code.to_colors();
        let mut grey = vec![255_u8; side * side];
        for y in 0..side {
            for x in 0..side {
                let (mx, my) = ((x / scale).wrapping_sub(4), (y / scale).wrapping_sub(4));
                if mx < n && my < n && colors[my * n + mx] == qrcode::Color::Dark {
                    grey[y * side + x] = 0;
                }
            }
        }
        (side as u32, side as u32, grey)
    }

    #[test]
    fn a_key_code_is_read_from_a_grey_picture_and_from_a_png() {
        let text = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567&uid=Demo%20Bob";
        let (w, h, grey) = picture(text, 4);
        assert_eq!(scan_grey(w, h, &grey).unwrap().as_deref(), Some(text));
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &grey,
            w,
            h,
            image::ExtendedColorType::L8,
        )
        .unwrap();
        assert_eq!(scan_file(&png).unwrap().as_deref(), Some(text));
        // The safety number of the MLS sessions is a code of the same kind.
        let sn = format!("whinchat-mls:1?sn={}", "0123456789".repeat(6));
        let (w, h, grey) = picture(&sn, 3);
        assert_eq!(scan_grey(w, h, &grey).unwrap(), Some(sn));
    }

    #[test]
    fn a_large_square_photo_is_made_small_enough_to_be_read() {
        // A square picture of a phone: made at most FILE_SIDE a side, it must still fit the
        // pixel bound of a frame.
        let text = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567";
        let (w, h, grey) = picture(text, 50);
        assert!(w > FILE_SIDE && h > FILE_SIDE, "{w}");
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &grey,
            w,
            h,
            image::ExtendedColorType::L8,
        )
        .unwrap();
        assert_eq!(scan_file(&png).unwrap().as_deref(), Some(text));
    }

    #[test]
    fn the_fuzz_seeds_are_read() {
        let key = include_bytes!("../../../fuzz/seeds/decoder_qr/key-code.png");
        assert_eq!(
            scan_file(key).unwrap().as_deref(),
            Some("whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567&uid=Demo%20Bob")
        );
        let mls = include_bytes!("../../../fuzz/seeds/decoder_qr/mls-code.png");
        assert!(
            scan_file(mls)
                .unwrap()
                .unwrap()
                .starts_with("whinchat-mls:1?sn=0123456789")
        );
    }

    #[test]
    fn a_palette_of_a_wrong_length_is_refused_not_a_panic() {
        // Found by the fuzz target: a PLTE chunk that is no whole number of colours.
        let bad = include_bytes!("../../../fuzz/seeds/decoder_qr/bad-palette.png");
        assert_eq!(scan_file(bad), Err(Refusal::Malformed));
    }

    #[test]
    fn hostile_pictures_and_codes_give_no_text() {
        // Sizes that do not match, are zero or too large.
        assert_eq!(scan_grey(10, 10, &[0; 99]), Err(Refusal::BadRequest));
        assert_eq!(scan_grey(0, 10, &[]), Err(Refusal::BadRequest));
        assert_eq!(scan_grey(5000, 1, &[0; 5000]), Err(Refusal::BadRequest));
        assert_eq!(
            scan_grey(1921, 1081, &vec![0; 1921 * 1081]),
            Err(Refusal::BadRequest)
        );
        // Noise, all black, all white: no code.
        let noise: Vec<u8> = (0..200 * 200_u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        assert_eq!(scan_grey(200, 200, &noise).unwrap(), None);
        assert_eq!(scan_grey(64, 64, &[0; 64 * 64]).unwrap(), None);
        assert_eq!(scan_grey(64, 64, &[255; 64 * 64]).unwrap(), None);
        // A code with control characters, or longer than the bound, is no text.
        let (w, h, grey) = picture("line\u{1b}[2Jbreak", 4);
        assert_eq!(scan_grey(w, h, &grey).unwrap(), None);
        let (w, h, grey) = picture(&"x".repeat(MAX_QR_TEXT_BYTES + 1), 2);
        assert_eq!(scan_grey(w, h, &grey).unwrap(), None);
        // Bytes that are not UTF-8.
        let code = qrcode::QrCode::new([0xff_u8, 0xfe, 0x80]).unwrap();
        let n = code.width();
        let side = (n + 8) * 4;
        let mut grey = vec![255_u8; side * side];
        for (i, c) in code.to_colors().iter().enumerate() {
            if *c == qrcode::Color::Dark {
                for dy in 0..4 {
                    for dx in 0..4 {
                        grey[((i / n + 4) * 4 + dy) * side + (i % n + 4) * 4 + dx] = 0;
                    }
                }
            }
        }
        assert_eq!(scan_grey(side as u32, side as u32, &grey).unwrap(), None);
        // A file that is no picture.
        assert!(scan_file(b"not a picture").is_err());
    }
}
