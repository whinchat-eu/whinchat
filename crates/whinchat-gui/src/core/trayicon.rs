//! The tray icon with the number of unread messages, drawn at run time.
//!
//! A round badge in the brand blue with the number in white, 64 by 64 pixels, written as
//! a PNG (stored deflate blocks, no compression library). A bitmap font of 5 by 7 pixels
//! keeps this free of font and image libraries. More than 99 shows `99+`.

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

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in data {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for x in data {
        a = (a + u32::from(*x)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// The PNG file of the badge for `count`.
pub fn png(count: u32) -> Vec<u8> {
    let px = pixels(count);
    // Every row starts with filter 0 (none).
    let mut raw = Vec::with_capacity(SIZE * (SIZE * 4 + 1));
    for row in px.chunks(SIZE * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    // zlib: header, stored blocks of at most 65535 bytes, Adler-32.
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(0xffff).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let len = u16::try_from(b.len()).unwrap_or(0);
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(b);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let size = u32::try_from(SIZE).unwrap_or(64).to_be_bytes();
    let mut head = Vec::new();
    head.extend_from_slice(&size);
    head.extend_from_slice(&size);
    head.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 bit, RGBA, no interlace
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Writes the icon for `count` into `dir` (private directory) and removes the older ones.
/// Returns the path of the file.
pub fn write(dir: &std::path::Path, count: u32) -> std::io::Result<std::path::PathBuf> {
    let name = format!("tray-{}.png", count.min(100));
    let path = dir.join(&name);
    if !path.exists() {
        super::fsutil::write_private_atomic(&path, &png(count))?;
    }
    for e in std::fs::read_dir(dir)?.flatten() {
        let other = e.file_name();
        let other = other.to_string_lossy();
        if other.starts_with("tray-")
            && std::path::Path::new(other.as_ref())
                .extension()
                .is_some_and(|x| x == "png")
            && other != name
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(path)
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
    fn the_file_is_a_png_with_valid_checks() {
        let data = png(12);
        assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
        let mut at = 8;
        let mut kinds = Vec::new();
        let mut idat = Vec::new();
        while at < data.len() {
            let len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            let body = &data[at + 4..at + 8 + len];
            let crc = u32::from_be_bytes(data[at + 8 + len..at + 12 + len].try_into().unwrap());
            assert_eq!(crc32(body), crc, "chunk checksum");
            kinds.push(String::from_utf8_lossy(&body[..4]).into_owned());
            if &body[..4] == b"IDAT" {
                idat.extend_from_slice(&body[4..]);
            }
            at += 12 + len;
        }
        assert_eq!(kinds, ["IHDR", "IDAT", "IEND"]);
        // The stored blocks give back the rows, and Adler-32 matches.
        let mut raw = Vec::new();
        let mut i = 2;
        loop {
            let last = idat[i] == 1;
            let len = usize::from(u16::from_le_bytes([idat[i + 1], idat[i + 2]]));
            raw.extend_from_slice(&idat[i + 5..i + 5 + len]);
            i += 5 + len;
            if last {
                break;
            }
        }
        assert_eq!(
            u32::from_be_bytes(idat[i..i + 4].try_into().unwrap()),
            adler32(&raw)
        );
        assert_eq!(raw.len(), SIZE * (SIZE * 4 + 1));
        assert_eq!(raw[0], 0, "filter none");
    }

    #[test]
    fn known_checksums() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn writing_keeps_only_the_current_icon() {
        let dir = super::super::settings::temp_dir("tray-icon");
        let a = write(&dir, 3).unwrap();
        assert!(a.exists());
        let b = write(&dir, 4).unwrap();
        assert!(b.exists() && !a.exists());
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        write(&dir, 4).unwrap();
        assert!(dir.join("keep.txt").exists());
        assert_eq!(
            write(&dir, 500).unwrap().file_name().unwrap(),
            "tray-100.png"
        );
    }
}
