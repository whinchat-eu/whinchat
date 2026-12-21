//! Ogg pages (RFC 3533) and the Opus headers (RFC 7845): a strict, bounded reader for what the
//! network sends, and a small writer for what the interface records.
//!
//! The reader accepts one logical stream of Opus with the channel mapping family 0 (mono or
//! stereo) and nothing else: no chained streams, no second stream, no gap in the page numbers,
//! no page with a wrong checksum. Every size is checked before it is used; the number of pages,
//! of packets and the size of a packet are limited (`whinchat_ipc::decoder`). It never panics.

use whinchat_ipc::decoder::{MAX_OGG_PACKET_BYTES, MAX_OGG_PAGES, MAX_OPUS_PACKETS, Refusal};

const CAPTURE: &[u8; 4] = b"OggS";
const HEADER_LEN: usize = 27;
/// A page is at most 27 + 255 + 255 * 255 bytes.
const MAX_PAGE_BYTES: usize = HEADER_LEN + 255 + 255 * 255;
/// `OpusTags` is not used; this much of it is accepted.
const MAX_TAGS_BYTES: usize = 64 * 1024;

/// What `OpusHead` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusHead {
    pub channels: u8,
    /// Samples (at 48 kHz) to drop from the start.
    pub pre_skip: u16,
    /// The gain to apply, in 1/256 dB.
    pub gain_q8: i16,
}

/// A parsed stream: the header and the audio packets.
#[derive(Debug)]
pub struct OpusStream<'a> {
    pub head: OpusHead,
    /// The audio packets in order (borrowed from the input when they lie in one page,
    /// else made).
    pub packets: Vec<std::borrow::Cow<'a, [u8]>>,
    /// The granule position of the last page (samples at 48 kHz, including the pre-skip), when
    /// the stream says one.
    pub end_granule: Option<u64>,
}

fn crc_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04c1_1db7
                } else {
                    r << 1
                };
            }
            *slot = r;
        }
        t
    })
}

/// The Ogg checksum (CRC-32, polynomial 0x04c11db7, no reflection, start 0) of `parts` in turn.
fn crc(parts: &[&[u8]]) -> u32 {
    let t = crc_table();
    let mut c = 0u32;
    for part in parts {
        for &b in *part {
            c = (c << 8) ^ t[usize::from((c >> 24) as u8 ^ b)];
        }
    }
    c
}

struct Page<'a> {
    flags: u8,
    granule: u64,
    serial: u32,
    seq: u32,
    /// The lengths of the lacing values.
    lacing: &'a [u8],
    body: &'a [u8],
    total: usize,
}

fn le32(b: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?))
}

fn parse_page(bytes: &[u8]) -> Result<Page<'_>, Refusal> {
    if bytes.len() < HEADER_LEN || &bytes[..4] != CAPTURE || bytes[4] != 0 {
        return Err(Refusal::Malformed);
    }
    let flags = bytes[5];
    if flags & !0x07 != 0 {
        return Err(Refusal::Malformed);
    }
    let granule = u64::from_le_bytes(bytes[6..14].try_into().map_err(|_| Refusal::Malformed)?);
    let serial = le32(&bytes[14..]).ok_or(Refusal::Malformed)?;
    let seq = le32(&bytes[18..]).ok_or(Refusal::Malformed)?;
    let stored = le32(&bytes[22..]).ok_or(Refusal::Malformed)?;
    let segments = usize::from(bytes[26]);
    let lacing = bytes
        .get(HEADER_LEN..HEADER_LEN + segments)
        .ok_or(Refusal::Malformed)?;
    let body_len: usize = lacing.iter().map(|l| usize::from(*l)).sum();
    let total = HEADER_LEN + segments + body_len;
    let body = bytes
        .get(HEADER_LEN + segments..total)
        .ok_or(Refusal::Malformed)?;
    debug_assert!(total <= MAX_PAGE_BYTES);
    // The checksum is over the page with its own field set to zero.
    let sum = crc(&[&bytes[..22], &[0; 4], &bytes[26..total]]);
    if sum != stored {
        return Err(Refusal::Malformed);
    }
    Ok(Page {
        flags,
        granule,
        serial,
        seq,
        lacing,
        body,
        total,
    })
}

fn parse_head(packet: &[u8]) -> Result<OpusHead, Refusal> {
    if packet.len() != 19 || &packet[..8] != b"OpusHead" {
        return Err(Refusal::Unsupported);
    }
    // Version 0 (major nibble 0); a later major version is not understood.
    if packet[8] >> 4 != 0 || packet[8] == 0 {
        return Err(Refusal::Unsupported);
    }
    let channels = packet[9];
    // Mapping family 0 only: mono or stereo.
    if packet[18] != 0 || !(1..=2).contains(&channels) {
        return Err(Refusal::Unsupported);
    }
    Ok(OpusHead {
        channels,
        pre_skip: u16::from_le_bytes([packet[10], packet[11]]),
        gain_q8: i16::from_le_bytes([packet[16], packet[17]]),
    })
}

/// Reads an Ogg Opus file.
///
/// FUZZ: entry point (`decoder_voice`).
///
/// # Errors
/// [`Refusal::Unsupported`] for a file that is not Ogg Opus of the supported kind,
/// [`Refusal::Malformed`] for broken pages, [`Refusal::TooLarge`] beyond a limit.
pub fn read_opus(bytes: &[u8]) -> Result<OpusStream<'_>, Refusal> {
    if !bytes.starts_with(CAPTURE) {
        return Err(Refusal::Unsupported);
    }
    let mut pos = 0usize;
    let mut pages = 0usize;
    let mut serial = 0u32;
    let mut expected_seq = 0u32;
    let mut eos = false;
    // The packet that goes over a page boundary.
    let mut partial: Vec<u8> = Vec::new();
    let mut have_partial = false;
    let mut head: Option<OpusHead> = None;
    let mut tags_seen = false;
    let mut packets: Vec<std::borrow::Cow<'_, [u8]>> = Vec::new();
    let mut end_granule = None;
    while pos < bytes.len() {
        if eos {
            // Anything after the end of the stream (a chained stream, or garbage).
            return Err(if bytes[pos..].starts_with(CAPTURE) {
                Refusal::Unsupported
            } else {
                Refusal::Malformed
            });
        }
        pages += 1;
        if pages > MAX_OGG_PAGES {
            return Err(Refusal::TooLarge);
        }
        let page = parse_page(&bytes[pos..])?;
        let first = pages == 1;
        if first {
            // The first page is the beginning of the stream and holds nothing but `OpusHead`.
            if page.flags & 0x02 == 0 || page.flags & 0x01 != 0 {
                return Err(Refusal::Malformed);
            }
            serial = page.serial;
            expected_seq = page.seq;
        } else if page.flags & 0x02 != 0 {
            return Err(Refusal::Unsupported);
        }
        if page.serial != serial {
            return Err(Refusal::Unsupported);
        }
        if page.seq != expected_seq {
            return Err(Refusal::Malformed);
        }
        expected_seq = expected_seq.wrapping_add(1);
        let continued = page.flags & 0x01 != 0;
        if continued != have_partial {
            return Err(Refusal::Malformed);
        }
        eos = page.flags & 0x04 != 0;
        let mut offset = 0usize;
        let mut run = 0usize;
        let mut completed = 0usize;
        for (i, &lace) in page.lacing.iter().enumerate() {
            run += usize::from(lace);
            if lace == 255 {
                if i + 1 == page.lacing.len() {
                    // Goes on in the next page.
                    let piece = &page.body[offset..offset + run];
                    if partial.len() + piece.len() > MAX_OGG_PACKET_BYTES {
                        return Err(Refusal::TooLarge);
                    }
                    partial.extend_from_slice(piece);
                    have_partial = true;
                    run = 0;
                    offset += piece.len();
                }
                continue;
            }
            let piece = &page.body[offset..offset + run];
            offset += run;
            run = 0;
            completed += 1;
            let packet: std::borrow::Cow<'_, [u8]> = if have_partial {
                if partial.len() + piece.len() > MAX_OGG_PACKET_BYTES {
                    return Err(Refusal::TooLarge);
                }
                partial.extend_from_slice(piece);
                have_partial = false;
                std::borrow::Cow::Owned(std::mem::take(&mut partial))
            } else {
                if piece.len() > MAX_OGG_PACKET_BYTES {
                    return Err(Refusal::TooLarge);
                }
                std::borrow::Cow::Borrowed(piece)
            };
            if head.is_none() {
                if !first || completed != 1 {
                    return Err(Refusal::Malformed);
                }
                head = Some(parse_head(&packet)?);
            } else if !tags_seen {
                if packet.len() > MAX_TAGS_BYTES || !packet.starts_with(b"OpusTags") {
                    return Err(Refusal::Malformed);
                }
                tags_seen = true;
            } else {
                if packets.len() >= MAX_OPUS_PACKETS {
                    return Err(Refusal::TooLarge);
                }
                packets.push(packet);
            }
        }
        if first && (completed != 1 || have_partial || page.lacing.is_empty()) {
            return Err(Refusal::Malformed);
        }
        // A page that ends no packet has the granule position -1.
        if completed > 0 && page.granule != u64::MAX {
            end_granule = Some(page.granule);
        }
        pos += page.total;
    }
    // The stream must have ended properly and carried both headers.
    if !eos || have_partial || !tags_seen {
        return Err(Refusal::Malformed);
    }
    let head = head.ok_or(Refusal::Malformed)?;
    Ok(OpusStream {
        head,
        packets,
        end_granule,
    })
}

// --- writing ---------------------------------------------------------------

/// Writes the pages of one Opus stream.
pub struct OggWriter {
    out: Vec<u8>,
    serial: u32,
    seq: u32,
}

impl OggWriter {
    #[must_use]
    pub fn new(serial: u32) -> Self {
        Self {
            out: Vec::new(),
            serial,
            seq: 0,
        }
    }

    /// One page with `packets` (each at most 255 * 254 bytes in all; callers keep pages small).
    fn page(&mut self, flags: u8, granule: u64, packets: &[&[u8]]) {
        let mut lacing = Vec::new();
        for p in packets {
            let mut left = p.len();
            while left >= 255 {
                lacing.push(255u8);
                left -= 255;
            }
            lacing.push(left as u8);
        }
        debug_assert!(lacing.len() <= 255);
        let mut page = Vec::with_capacity(HEADER_LEN + lacing.len());
        page.extend_from_slice(CAPTURE);
        page.push(0);
        page.push(flags);
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&self.serial.to_le_bytes());
        page.extend_from_slice(&self.seq.to_le_bytes());
        page.extend_from_slice(&[0; 4]);
        page.push(lacing.len() as u8);
        page.extend_from_slice(&lacing);
        for p in packets {
            page.extend_from_slice(p);
        }
        let sum = crc(&[&page]);
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        self.out.extend_from_slice(&page);
        self.seq += 1;
    }

    /// `OpusHead` and `OpusTags` (with a vendor string and no comments).
    pub fn headers(&mut self, channels: u8, pre_skip: u16, input_rate: u32) {
        let mut head = Vec::with_capacity(19);
        head.extend_from_slice(b"OpusHead");
        head.push(1);
        head.push(channels);
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&input_rate.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        self.page(0x02, 0, &[&head]);
        let vendor = b"whinchat";
        let mut tags = Vec::new();
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        tags.extend_from_slice(vendor);
        tags.extend_from_slice(&0u32.to_le_bytes());
        self.page(0x00, 0, &[&tags]);
    }

    /// A page of audio packets that end at `granule`; `last` ends the stream.
    pub fn audio(&mut self, granule: u64, packets: &[&[u8]], last: bool) {
        self.page(if last { 0x04 } else { 0x00 }, granule, packets);
    }

    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with exactly the given lacing values and body, a valid checksum.
    fn raw_page(
        flags: u8,
        granule: u64,
        serial: u32,
        seq: u32,
        lacing: &[u8],
        body: &[u8],
    ) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(CAPTURE);
        p.extend_from_slice(&[0, flags]);
        p.extend_from_slice(&granule.to_le_bytes());
        p.extend_from_slice(&serial.to_le_bytes());
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&[0; 4]);
        p.push(lacing.len() as u8);
        p.extend_from_slice(lacing);
        p.extend_from_slice(body);
        let sum = crc(&[&p]);
        p[22..26].copy_from_slice(&sum.to_le_bytes());
        p
    }

    fn head_bytes() -> Vec<u8> {
        let mut h = b"OpusHead".to_vec();
        h.extend_from_slice(&[1, 1, 0x38, 0x01, 0x80, 0xbb, 0, 0, 0, 0, 0]);
        h
    }

    fn tags_bytes() -> Vec<u8> {
        let mut t = b"OpusTags".to_vec();
        t.extend_from_slice(&[0; 8]);
        t
    }

    /// Both header pages (seq 0 and 1), then `rest`.
    fn file(rest: &[Vec<u8>]) -> Vec<u8> {
        let h = head_bytes();
        let t = tags_bytes();
        let mut out = raw_page(0x02, 0, 9, 0, &[h.len() as u8], &h);
        out.extend(raw_page(0, 0, 9, 1, &[t.len() as u8], &t));
        for p in rest {
            out.extend_from_slice(p);
        }
        out
    }

    fn stream(packets: &[&[u8]], granule: u64) -> Vec<u8> {
        let mut w = OggWriter::new(7);
        w.headers(1, 312, 48_000);
        w.audio(granule, packets, true);
        w.finish()
    }

    #[test]
    fn what_the_writer_writes_the_reader_reads() {
        let ogg = stream(&[b"abc", b"defg"], 960);
        let s = read_opus(&ogg).unwrap();
        assert_eq!(s.packets.len(), 2);
        assert_eq!(&*s.packets[1], b"defg");
        assert_eq!(s.end_granule, Some(960));
        assert_eq!(s.head.pre_skip, 312);
        assert_eq!(s.head.channels, 1);
    }

    #[test]
    fn a_packet_over_a_page_boundary_is_joined() {
        // 600 bytes: laces 255, 255, 90; the first page carries 510 bytes and goes on.
        let big: Vec<u8> = (0..600u32).map(|i| i as u8).collect();
        let a = raw_page(0, u64::MAX, 9, 2, &[255, 255], &big[..510]);
        let b = raw_page(0x05, 960, 9, 3, &[90], &big[510..]);
        let bytes = file(&[a, b]);
        let s = read_opus(&bytes).unwrap();
        assert_eq!(s.packets.len(), 1);
        assert_eq!(&*s.packets[0], &big[..]);
        assert_eq!(s.end_granule, Some(960));
    }

    #[test]
    fn a_packet_that_grows_without_end_is_refused() {
        let chunk = vec![1u8; 255 * 255];
        let lacing = [255u8; 255];
        let mut pages = Vec::new();
        for i in 0..2u32 {
            pages.push(raw_page(
                u8::from(i != 0),
                u64::MAX,
                9,
                2 + i,
                &lacing,
                &chunk,
            ));
        }
        assert_eq!(read_opus(&file(&pages)).unwrap_err(), Refusal::TooLarge);
    }

    #[test]
    fn broken_page_structure_is_refused() {
        let ok = raw_page(0x04, 960, 9, 2, &[1], b"x");
        assert!(read_opus(&file(std::slice::from_ref(&ok))).is_ok());
        // A packet that continues, but nothing came before; a break in the page numbers;
        // another stream's page; a second beginning; a page after the end.
        let cont = raw_page(0x05, 960, 9, 2, &[1], b"x");
        let gap = raw_page(0x04, 960, 9, 3, &[1], b"x");
        let other = raw_page(0x04, 960, 8, 2, &[1], b"x");
        let bos = raw_page(0x06, 960, 9, 2, &[1], b"x");
        for (name, bad, want) in [
            ("continued", cont, Refusal::Malformed),
            ("gap", gap, Refusal::Malformed),
            ("serial", other, Refusal::Unsupported),
            ("bos", bos, Refusal::Unsupported),
        ] {
            assert_eq!(read_opus(&file(&[bad])).unwrap_err(), want, "{name}");
        }
        let after = [ok.clone(), raw_page(0x04, 960, 9, 3, &[1], b"y")];
        // (A further page after the end looks like a chained stream.)
        assert_eq!(read_opus(&file(&after)).unwrap_err(), Refusal::Unsupported);
        // No end of stream.
        let open = raw_page(0x00, 960, 9, 2, &[1], b"x");
        assert_eq!(read_opus(&file(&[open])).unwrap_err(), Refusal::Malformed);
        // Reserved flag bits.
        let flags = raw_page(0x14, 960, 9, 2, &[1], b"x");
        assert_eq!(read_opus(&file(&[flags])).unwrap_err(), Refusal::Malformed);
    }

    #[test]
    fn a_wrong_checksum_is_refused() {
        let mut ogg = stream(&[b"abc"], 960);
        let last = ogg.len() - 1;
        ogg[last] ^= 1;
        assert_eq!(read_opus(&ogg).unwrap_err(), Refusal::Malformed);
    }

    #[test]
    fn chained_and_foreign_streams_are_refused() {
        let a = stream(&[b"x"], 960);
        let mut chained = a.clone();
        chained.extend_from_slice(&a);
        assert_eq!(read_opus(&chained).unwrap_err(), Refusal::Unsupported);
        let mut garbage = a.clone();
        garbage.extend_from_slice(b"junk");
        assert_eq!(read_opus(&garbage).unwrap_err(), Refusal::Malformed);
        assert_eq!(read_opus(b"RIFF....").unwrap_err(), Refusal::Unsupported);
        assert_eq!(read_opus(b"").unwrap_err(), Refusal::Unsupported);
    }

    #[test]
    fn truncated_files_are_refused_at_every_length() {
        let ogg = stream(&[b"abc", b"defg"], 960);
        for n in 0..ogg.len() {
            assert!(read_opus(&ogg[..n]).is_err(), "length {n}");
        }
    }

    #[test]
    fn the_head_is_checked() {
        let edits: [(&str, usize, u8); 5] = [
            ("major version", 8, 0x10),
            ("version 0", 8, 0),
            ("no channel", 9, 0),
            ("three channels", 9, 3),
            ("mapping family", 18, 1),
        ];
        for (name, at, value) in edits {
            let mut h = head_bytes();
            h[at] = value;
            let t = tags_bytes();
            let mut out = raw_page(0x02, 0, 9, 0, &[h.len() as u8], &h);
            out.extend(raw_page(0x04, 0, 9, 1, &[t.len() as u8], &t));
            assert_eq!(read_opus(&out).unwrap_err(), Refusal::Unsupported, "{name}");
        }
        // The head must be 19 bytes and alone on the first page.
        let mut long = head_bytes();
        long.push(0);
        let t = tags_bytes();
        let mut out = raw_page(0x02, 0, 9, 0, &[long.len() as u8], &long);
        out.extend(raw_page(0x04, 0, 9, 1, &[t.len() as u8], &t));
        assert_eq!(read_opus(&out).unwrap_err(), Refusal::Unsupported);
    }

    #[test]
    fn too_many_pages_are_refused() {
        let mut pages = Vec::new();
        for i in 0..=(MAX_OGG_PAGES as u32) {
            pages.push(raw_page(0, u64::MAX, 9, 2 + i, &[], &[]));
        }
        assert_eq!(read_opus(&file(&pages)).unwrap_err(), Refusal::TooLarge);
    }
}
