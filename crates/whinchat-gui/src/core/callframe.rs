//! A decoded video picture of a call as something QML can show: a `data:image/bmp` URL.
//!
//! The media process hands over planar YUV 4:2:0; the call view draws it as an `Image`. BMP needs
//! no encoder, and the pictures are small (the view asks for at most [`MAX_WIDTH`] pixels across,
//! larger ones are thinned by whole steps). Nothing is stored: the caller keeps the newest
//! picture and asks for the URL when it draws.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// The widest picture handed to the interface.
pub const MAX_WIDTH: usize = 640;

/// BT.601 limited-range YUV to RGB, in integers.
fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = i32::from(y) - 16;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let r = (298 * c + 409 * e + 128) >> 8;
    let g = (298 * c - 100 * d - 208 * e + 128) >> 8;
    let b = (298 * c + 516 * d + 128) >> 8;
    [r, g, b].map(|x| u8::try_from(x.clamp(0, 255)).unwrap_or(0))
}

/// The BMP file (24 bit, bottom-up) of an I420 picture. `None` when the sizes do not fit the
/// data: odd or zero sides, a plane that is too short.
#[must_use]
pub fn bmp(width: u16, height: u16, i420: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (usize::from(width), usize::from(height));
    if w == 0 || h == 0 || w % 2 == 1 || h % 2 == 1 || i420.len() != w * h * 3 / 2 {
        return None;
    }
    let step = w.div_ceil(MAX_WIDTH);
    let (ow, oh) = (w / step, h / step);
    let row = (ow * 3).div_ceil(4) * 4;
    let size = 54 + row * oh;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&i32::try_from(ow).ok()?.to_le_bytes());
    out.extend_from_slice(&i32::try_from(oh).ok()?.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    let (yp, rest) = i420.split_at(w * h);
    let (up, vp) = rest.split_at(w * h / 4);
    for oy in (0..oh).rev() {
        let sy = oy * step;
        for ox in 0..ow {
            let sx = ox * step;
            let c = (sy / 2) * (w / 2) + sx / 2;
            let [r, g, b] = rgb(yp[sy * w + sx], up[c], vp[c]);
            out.extend_from_slice(&[b, g, r]);
        }
        out.resize(out.len() + (row - ow * 3), 0);
    }
    Some(out)
}

/// The same as a `data:` URL; `""` when the picture does not fit its size.
#[must_use]
pub fn bmp_data_url(width: u16, height: u16, i420: &[u8]) -> String {
    bmp(width, height, i420).map_or_else(String::new, |b| {
        format!("data:image/bmp;base64,{}", STANDARD.encode(b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: u16, h: u16) -> Vec<u8> {
        let (w, h) = (usize::from(w), usize::from(h));
        let mut v = vec![128; w * h * 3 / 2];
        v[..w * h].fill(235);
        v
    }

    #[test]
    fn a_picture_becomes_a_bmp_of_the_right_size() {
        let b = bmp(4, 2, &grey(4, 2)).unwrap();
        assert_eq!(&b[..2], b"BM");
        // 4 pixels of 3 bytes are 12, a multiple of 4: two rows.
        assert_eq!(b.len(), 54 + 12 * 2);
        assert_eq!(&b[54..57], &[255, 255, 255], "white stays white");
    }

    #[test]
    fn rows_are_padded_to_four_bytes() {
        let b = bmp(2, 2, &grey(2, 2)).unwrap();
        assert_eq!(b.len(), 54 + 8 * 2);
    }

    #[test]
    fn a_wide_picture_is_thinned_and_a_bad_size_is_refused() {
        let b = bmp(1920, 1080, &grey(1920, 1080)).unwrap();
        let w = i32::from_le_bytes(b[18..22].try_into().unwrap());
        assert!(usize::try_from(w).unwrap() <= MAX_WIDTH, "{w}");
        for (w, h, len) in [(0, 2, 0), (3, 2, 9), (4, 4, 5), (4, 2, 11)] {
            assert!(bmp(w, h, &vec![0; len]).is_none(), "{w}x{h} {len}");
        }
        assert_eq!(bmp_data_url(4, 4, &[]), "");
        assert!(bmp_data_url(2, 2, &grey(2, 2)).starts_with("data:image/bmp;base64,"));
    }
}
