//! The files of the demo accounts: invented, made on demand, never read from disk.

use futures::stream::BoxStream;
use whinchat_protocol::{
    AttachmentChunk, AttachmentKind, Error, ErrorKind, Result, attachment::CHUNK_BYTES,
};

/// What a demo attachment id stands for.
pub struct Blob {
    pub name: &'static str,
    pub mime: &'static str,
    pub kind: AttachmentKind,
    pub image: bool,
    /// Size of the file; images have the size of their picture.
    pub size: u64,
    /// The download takes a moment, so progress and cancel can be tried.
    pub slow: bool,
}

/// The files the seeded messages carry, by attachment id.
pub fn blob(id: &str) -> Option<Blob> {
    Some(match id {
        "demo-picture" => Blob {
            name: "harbour-sketch.png",
            mime: "image/png",
            kind: AttachmentKind::Image,
            image: true,
            size: picture(96, 60).len() as u64,
            slow: false,
        },
        "demo-notes" => Blob {
            name: "meeting-notes.txt",
            mime: "text/plain",
            kind: AttachmentKind::Document,
            image: false,
            size: 12 * 1024,
            slow: false,
        },
        "demo-archive" => Blob {
            name: "build-logs.zip",
            mime: "application/zip",
            kind: AttachmentKind::Other,
            image: false,
            size: 3 * 1024 * 1024,
            slow: true,
        },
        "demo-voice" => Blob {
            name: "voice-message.ogg",
            mime: "audio/ogg",
            kind: AttachmentKind::Audio,
            image: false,
            size: voice().len() as u64,
            slow: false,
        },
        _ => return None,
    })
}

/// The demo's voice message: `DEMO` and 3 seconds of a gliding tone as mono PCM at 24 kHz (the
/// demo's decoder does not run a codec, see `core::decode::Passthrough`).
pub fn voice() -> Vec<u8> {
    let mut out = b"DEMO".to_vec();
    for i in 0..72_000u32 {
        let t = f64::from(i) / 24_000.0;
        let swell = (t * std::f64::consts::PI / 3.0).sin().powi(2);
        let tone = (t * (220.0 + 60.0 * t) * std::f64::consts::TAU).sin();
        out.extend_from_slice(&((tone * swell * 9000.0) as i16).to_le_bytes());
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    let from = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[from..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// A PNG of `w` x `h` pixels with a colour gradient, stored without compression.
pub fn picture(w: u32, h: u32) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let v = |n: u32, m: u32| u8::try_from(n * 255 / m.max(1)).unwrap_or(255);
            raw.extend_from_slice(&[v(x, w), v(y, h), 160]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut rest = raw.as_slice();
    loop {
        let (now, later) = rest.split_at(rest.len().min(65_535));
        z.push(u8::from(later.is_empty()));
        let n = u16::try_from(now.len()).unwrap_or(0);
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(now);
        rest = later;
        if rest.is_empty() {
            break;
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = Vec::new();
    head.extend_from_slice(&w.to_be_bytes());
    head.extend_from_slice(&h.to_be_bytes());
    head.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The bytes of a file: the picture, or invented text up to its size.
pub fn content(b: &Blob) -> Vec<u8> {
    if b.image {
        return picture(96, 60);
    }
    if b.kind == AttachmentKind::Audio {
        return voice();
    }
    let line = b"Synthetic demo content, nothing real is in this file.\n";
    line.iter()
        .copied()
        .cycle()
        .take(usize::try_from(b.size).unwrap_or(0))
        .collect()
}

/// The bytes as chunks, in order; a slow file waits a little between them.
/// Fails with `InvalidInput` when it is above `max_bytes`.
pub fn stream(
    bytes: Vec<u8>,
    max_bytes: u64,
    slow: bool,
) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
    if bytes.len() as u64 > max_bytes {
        return Err(Error::new(ErrorKind::InvalidInput, "file too big"));
    }
    Ok(Box::pin(futures::stream::unfold(
        (bytes, 0usize),
        move |(bytes, at)| async move {
            if at >= bytes.len() {
                return None;
            }
            if slow {
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
            let end = (at + CHUNK_BYTES).min(bytes.len());
            let c = AttachmentChunk {
                offset: at as u64,
                data: bytes[at..end].to_vec(),
            };
            Some((Ok(c), (bytes, end)))
        },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[test]
    fn the_picture_is_a_png() {
        let p = picture(8, 4);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[p.len() - 8..p.len() - 4], b"IEND");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn every_blob_has_the_size_it_says() {
        for id in ["demo-picture", "demo-notes", "demo-archive", "demo-voice"] {
            let b = blob(id).unwrap();
            assert_eq!(content(&b).len() as u64, b.size, "{id}");
        }
        assert!(blob("other").is_none());
    }

    #[tokio::test]
    async fn the_stream_chunks_in_order_and_honours_the_limit() {
        let bytes = vec![7u8; CHUNK_BYTES * 2 + 5];
        let mut s = stream(bytes.clone(), u64::MAX, false).unwrap();
        let mut got = Vec::new();
        while let Some(c) = s.next().await {
            let c = c.unwrap();
            assert_eq!(c.offset as usize, got.len());
            got.extend(c.data);
        }
        assert_eq!(got, bytes);
        assert!(stream(bytes, 10, false).is_err());
    }
}
