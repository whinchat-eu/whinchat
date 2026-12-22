//! Keeps a PNG to the chunks the decoder needs, before the PNG library sees it.
//!
//! Text chunks (`tEXt`, `zTXt`, `iTXt`), the colour profile (`iCCP`) and the animation chunks
//! are compressed and so can inflate far beyond their size on the wire; they are of no use
//! here (the picture is re-encoded without metadata). Rather than trust the library's limits for
//! them, every chunk except the critical ones and a small `eXIf` (the camera's rotation) is
//! dropped. The chunks that stay are copied as they are (their CRCs are checked by the library).
//! The result is never larger than the input. A palette that is no whole number of colours
//! (1 to 256) is refused: the PNG library panics on one.

use whinchat_ipc::decoder::Refusal;

const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
/// The most chunks other than `IDAT` that are looked at.
const MAX_OTHER_CHUNKS: usize = 4096;
/// The largest `eXIf` chunk that is kept (the orientation is in the first bytes).
const MAX_EXIF: usize = 64 * 1024;

pub fn filter(bytes: &[u8]) -> Result<Vec<u8>, Refusal> {
    if !bytes.starts_with(&SIGNATURE) {
        return Err(Refusal::Malformed);
    }
    let mut out = Vec::with_capacity(bytes.len().min(1 << 20));
    out.extend_from_slice(&SIGNATURE);
    let (mut pos, mut other) = (SIGNATURE.len(), 0usize);
    while pos < bytes.len() {
        let head = bytes.get(pos..pos + 8).ok_or(Refusal::Malformed)?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = [head[4], head[5], head[6], head[7]];
        if len > 0x7fff_ffff {
            return Err(Refusal::Malformed);
        }
        // length, type, data, CRC
        let end = pos
            .checked_add(12)
            .and_then(|p| p.checked_add(len))
            .filter(|e| *e <= bytes.len())
            .ok_or(Refusal::Malformed)?;
        let keep = match &kind {
            b"IDAT" => true,
            b"PLTE" if len == 0 || !len.is_multiple_of(3) || len > 3 * 256 => {
                return Err(Refusal::Malformed);
            }
            b"IHDR" | b"PLTE" | b"tRNS" | b"IEND" => {
                other += 1;
                true
            }
            b"eXIf" => {
                other += 1;
                len <= MAX_EXIF
            }
            _ => {
                other += 1;
                false
            }
        };
        if other > MAX_OTHER_CHUNKS {
            return Err(Refusal::TooLarge);
        }
        if keep {
            out.extend_from_slice(&bytes[pos..end]);
        }
        pos = end;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(data);
        out.extend([0, 0, 0, 0]); // CRC: the library checks it, not this filter
    }

    fn png(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut v = SIGNATURE.to_vec();
        for (k, d) in chunks {
            chunk(k, d, &mut v);
        }
        v
    }

    #[test]
    fn only_the_needed_chunks_stay() {
        let input = png(&[
            (b"IHDR", vec![0; 13]),
            (b"iCCP", vec![1; 5000]),
            (b"zTXt", vec![2; 5000]),
            (b"acTL", vec![0; 8]),
            (b"IDAT", vec![3; 10]),
            (b"eXIf", vec![4; 20]),
            (b"tEXt", vec![5; 100]),
            (b"IEND", vec![]),
        ]);
        let want = png(&[
            (b"IHDR", vec![0; 13]),
            (b"IDAT", vec![3; 10]),
            (b"eXIf", vec![4; 20]),
            (b"IEND", vec![]),
        ]);
        assert_eq!(filter(&input).unwrap(), want);
    }

    #[test]
    fn hostile_input_is_refused_or_cut_down_never_larger() {
        // A chunk that claims more than there is, and a length near the end of the range.
        for len in [100u32, u32::MAX, 0x7fff_ffff, 0x8000_0000] {
            let mut v = SIGNATURE.to_vec();
            v.extend(len.to_be_bytes());
            v.extend(b"iCCP");
            v.extend([0; 20]);
            assert_eq!(filter(&v), Err(Refusal::Malformed), "{len:x}");
        }
        // No signature, a cut-off header, nothing after the signature.
        assert!(filter(b"GIF89a").is_err());
        assert!(filter(&SIGNATURE[..4]).is_err());
        let mut cut = SIGNATURE.to_vec();
        cut.extend([0, 0, 0]);
        assert_eq!(filter(&cut), Err(Refusal::Malformed));
        assert_eq!(filter(&SIGNATURE).unwrap(), SIGNATURE);
        // A flood of tiny chunks.
        let mut flood = SIGNATURE.to_vec();
        for _ in 0..=MAX_OTHER_CHUNKS {
            chunk(b"tEXt", b"", &mut flood);
        }
        assert_eq!(filter(&flood), Err(Refusal::TooLarge));
        // A palette that is no whole number of colours, empty, or more than 256.
        for len in [0, 2, 41, 3 * 257] {
            let bad = png(&[(b"IHDR", vec![0; 13]), (b"PLTE", vec![0; len])]);
            assert_eq!(filter(&bad), Err(Refusal::Malformed), "{len}");
        }
        let good = png(&[(b"IHDR", vec![0; 13]), (b"PLTE", vec![0; 3 * 256])]);
        assert_eq!(filter(&good).unwrap(), good);
        // Many IDAT chunks are fine; an oversized eXIf is dropped.
        let mut idat = SIGNATURE.to_vec();
        for _ in 0..10_000 {
            chunk(b"IDAT", b"", &mut idat);
        }
        chunk(b"eXIf", &vec![0; MAX_EXIF + 1], &mut idat);
        let out = filter(&idat).unwrap();
        assert!(out.len() < idat.len());
        assert!(out.len() >= SIGNATURE.len() + 10_000 * 12);
    }
}
