//! The tray icon with the number of unread messages, drawn at run time.
//!
//! A round badge in the brand blue with the number in white, 64 by 64 pixels, handed to the
//! tray as raw pixels (`IconPixmap`, so no file and no image library). A bitmap font of 5 by
//! 7 pixels keeps this free of font libraries. More than 99 shows `99+`.

const SIZE: usize = 64;
const BLUE: [u8; 4] = [0x3a, 0x65, 0x93, 0xff];
const ORANGE: [u8; 4] = [0xf5, 0x9a, 0x4e, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// Glyphs 0 to 9 and `+`: seven rows of five bits (the left pixel is bit 4).
const GLYPHS: [[u8; 7]; 11] = [
    [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
    [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
    [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
    [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
    [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
    [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
    [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
    [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
];

/// The text on the badge: the number, `99+` above 99.
pub fn badge_text(count: u32) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

/// The RGBA pixels (row by row, 64 by 64) of the badge for `count` (not 0).
pub fn pixels(count: u32) -> Vec<u8> {
    let mut px = vec![0u8; SIZE * SIZE * 4];
    let mid = SIZE as f32 / 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x as f32 + 0.5 - mid, y as f32 + 0.5 - mid);
            let d = (dx * dx + dy * dy).sqrt();
            // A ring of the second brand colour, the disc inside, soft edge of one pixel.
            let (colour, edge) = if d > mid - 5.0 {
                (ORANGE, mid - d)
            } else {
                (BLUE, mid - 5.0 - d + 1.0)
            };
            let alpha = edge.clamp(0.0, 1.0);
            if alpha > 0.0 {
                let o = (y * SIZE + x) * 4;
                px[o..o + 3].copy_from_slice(&colour[..3]);
                px[o + 3] = (alpha * 255.0) as u8;
            }
        }
    }
    let text = badge_text(count);
    let glyphs: Vec<&[u8; 7]> = text
        .chars()
        .map(|c| &GLYPHS[c.to_digit(10).map_or(10, |d| d as usize)])
        .collect();
    // The biggest scale in which the text fits inside the disc.
    let n = glyphs.len();
    let scale = match n {
        1 => 6,
        2 => 4,
        _ => 3,
    };
    let (width, height) = ((n * 6 - 1) * scale, 7 * scale);
    let (left, top) = ((SIZE - width) / 2, (SIZE - height) / 2);
    for (i, g) in glyphs.iter().enumerate() {
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5 {
                if bits & (0x10 >> col) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let x = left + (i * 6 + col) * scale + sx;
                        let y = top + row * scale + sy;
                        let o = (y * SIZE + x) * 4;
                        px[o..o + 4].copy_from_slice(&WHITE);
                    }
                }
            }
        }
    }
    px
}

/// The badge as the tray protocol wants it: `ARGB32`, one byte each, alpha first, and its
/// width and height.
pub fn argb(count: u32) -> (i32, i32, Vec<u8>) {
    let mut px = pixels(count);
    for p in px.as_chunks_mut::<4>().0 {
        p.rotate_right(1);
    }
    (SIZE as i32, SIZE as i32, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_caps_at_99_plus() {
        assert_eq!(badge_text(1), "1");
        assert_eq!(badge_text(99), "99");
        assert_eq!(badge_text(100), "99+");
        assert_eq!(badge_text(u32::MAX), "99+");
    }

    fn white_pixels(count: u32) -> usize {
        pixels(count)
            .chunks(4)
            .filter(|p| p == &WHITE.as_slice())
            .count()
    }

    #[test]
    fn the_number_is_drawn_inside_the_disc() {
        let px = pixels(7);
        let at = |x: usize, y: usize| &px[(y * SIZE + x) * 4..(y * SIZE + x) * 4 + 4];
        assert_eq!(at(0, 0)[3], 0, "the corner is transparent");
        assert_eq!(at(32, 2)[..3], ORANGE[..3], "the ring");
        assert_eq!(at(10, 32)[..3], BLUE[..3], "the disc");
        // Different numbers look different.
        assert!(white_pixels(7) > 0);
        assert_ne!(pixels(7), pixels(8));
        assert!(white_pixels(100) > 0 && pixels(100) == pixels(5000));
        // Nothing white leaves the disc: the corners stay transparent.
        for n in [1, 10, 99, 100] {
            let px = pixels(n);
            for (x, y) in [(2, 2), (61, 2), (2, 61), (61, 61)] {
                assert_eq!(px[(y * SIZE + x) * 4 + 3], 0);
            }
        }
    }

    #[test]
    fn the_tray_protocol_gets_alpha_first() {
        let (w, h, px) = argb(7);
        assert_eq!((w, h, px.len()), (64, 64, 64 * 64 * 4));
        let rgba = pixels(7);
        let o = (32 * SIZE + 10) * 4;
        assert_eq!(px[o], rgba[o + 3], "alpha");
        assert_eq!(px[o + 1..o + 4], rgba[o..o + 3], "red, green, blue");
        assert_eq!(px[3], 0, "a transparent corner stays transparent");
    }
}
