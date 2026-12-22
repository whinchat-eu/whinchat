//! The on-disk log of one account: append-only segment files of encrypted
//! frames.
//!
//! ```text
//! file   = header frame*
//! header = "WCS1" version(1) 0 0 0 segment-id(u64 BE)                 16 bytes
//! frame  = seq(u64 BE) len(u32 BE) nonce(24) ciphertext(len)          len >= 16
//! ```
//!
//! The ciphertext is the XChaCha20-Poly1305 sealing of one record (`record.rs`)
//! with the associated data `"wcs1" | len(account) | account | segment-id | seq`.
//! A frame therefore only opens in its own account, its own segment and under
//! its own sequence number. The sequence numbers of an account only grow;
//! the reader skips a frame whose number is not above the last one it took (a
//! replayed or moved frame) and counts it. A frame that does not open is skipped
//! and counted; one that is cut off at the end of the file (a crash while
//! writing) is ignored, and the writer truncates it before it appends.
//! Frames are never rewritten in place: deleting and pruning append a record,
//! and a compaction writes new segments and then removes the old ones.

use std::path::{Path, PathBuf};

use super::crypto::{DataKey, NONCE_LEN, TAG_LEN};
use super::record::{MAX_PLAIN, Rec};
use crate::core::fsutil;

const MAGIC: &[u8; 4] = b"WCS1";
const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 16;
const FRAME_HEAD: usize = 8 + 4 + NONCE_LEN;
/// The largest ciphertext a frame may carry.
pub const MAX_CIPHERTEXT: usize = MAX_PLAIN + TAG_LEN;
/// A new segment starts when the current one would pass this.
pub const SEGMENT_MAX: u64 = 8 * 1024 * 1024;

/// The associated data of a frame.
fn associated_data(account: &str, segment: u64, seq: u64) -> Vec<u8> {
    let mut ad = Vec::with_capacity(account.len() + 24);
    ad.extend_from_slice(b"wcs1");
    ad.extend_from_slice(
        &u16::try_from(account.len())
            .unwrap_or(u16::MAX)
            .to_be_bytes(),
    );
    ad.extend_from_slice(account.as_bytes());
    ad.extend_from_slice(&segment.to_be_bytes());
    ad.extend_from_slice(&seq.to_be_bytes());
    ad
}

pub fn encode_header(segment: u64) -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[..4].copy_from_slice(MAGIC);
    h[4] = VERSION;
    h[8..].copy_from_slice(&segment.to_be_bytes());
    h
}

/// One sealed frame; `None` when the plain bytes are too big or there is no randomness.
pub fn encode_frame(
    key: &DataKey,
    account: &str,
    segment: u64,
    seq: u64,
    plain: &[u8],
) -> Option<Vec<u8>> {
    if plain.len() > MAX_PLAIN {
        return None;
    }
    let (nonce, ct) = key.seal(&associated_data(account, segment, seq), plain)?;
    let mut f = Vec::with_capacity(FRAME_HEAD + ct.len());
    f.extend_from_slice(&seq.to_be_bytes());
    f.extend_from_slice(&u32::try_from(ct.len()).ok()?.to_be_bytes());
    f.extend_from_slice(&nonce);
    f.extend_from_slice(&ct);
    Some(f)
}

/// What reading one segment found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The header is ours, of this segment id.
    pub header_ok: bool,
    /// Frames that opened and were taken.
    pub good: usize,
    /// Frames that did not open (damaged, wrong key, other account or segment).
    pub bad: usize,
    /// Frames that opened but did not have a higher sequence number than before.
    pub replayed: usize,
    /// Frames that opened after a hole in the sequence numbers: frames or whole
    /// segments were cut out of the middle of the log.
    pub gaps: usize,
    /// The file ends inside a frame (or inside the header).
    pub partial_tail: bool,
    /// The bytes up to which the file is whole: a writer may truncate to here.
    pub valid_len: usize,
    /// The reading stopped at a frame it could not step over (an impossible length).
    pub broken: bool,
}

/// Reads one segment: calls `on_record(seq, plain)` for every frame that opens
/// and is above `*last_seq`, which is raised to it.
pub fn parse(
    key: &DataKey,
    account: &str,
    segment: u64,
    bytes: &[u8],
    last_seq: &mut u64,
    on_record: &mut dyn FnMut(u64, &[u8]),
) -> Parsed {
    let mut p = Parsed::default();
    if bytes.len() < HEADER_LEN {
        p.partial_tail = true;
        return p;
    }
    if bytes[..4] != *MAGIC || bytes[4] != VERSION || bytes[8..HEADER_LEN] != segment.to_be_bytes()
    {
        return p;
    }
    p.header_ok = true;
    let mut at = HEADER_LEN;
    p.valid_len = at;
    while at < bytes.len() {
        if bytes.len() - at < FRAME_HEAD {
            p.partial_tail = true;
            break;
        }
        let seq = u64::from_be_bytes(bytes[at..at + 8].try_into().expect("8 bytes"));
        let len = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().expect("4 bytes")) as usize;
        if !(TAG_LEN..=MAX_CIPHERTEXT).contains(&len) {
            p.bad += 1;
            p.broken = true;
            break;
        }
        if bytes.len() - at < FRAME_HEAD + len {
            p.partial_tail = true;
            break;
        }
        let nonce: [u8; NONCE_LEN] = bytes[at + 12..at + FRAME_HEAD]
            .try_into()
            .expect("24 bytes");
        let ct = &bytes[at + FRAME_HEAD..at + FRAME_HEAD + len];
        match key.open(&associated_data(account, segment, seq), &nonce, ct) {
            None => p.bad += 1,
            Some(_) if seq <= *last_seq => p.replayed += 1,
            Some(plain) => {
                // The writer counts up by one, a compaction continues where the old log
                // ended; only the very first frame of a log may start anywhere.
                p.gaps += usize::from(*last_seq != 0 && seq > *last_seq + 1);
                *last_seq = seq;
                p.good += 1;
                on_record(seq, &plain);
            }
        }
        at += FRAME_HEAD + len;
        p.valid_len = at;
    }
    p
}

/// A segment entry point for the fuzz target: any bytes, a fixed key.
#[cfg(fuzzing)]
pub fn fuzz_parse(bytes: &[u8]) {
    let key = DataKey::from_bytes([7; 32]);
    let mut last = 0;
    let mut n = 0usize;
    let p = parse(&key, "fuzz", 1, bytes, &mut last, &mut |_, plain| {
        n += usize::from(Rec::decode(plain).is_some());
    });
    assert!(p.valid_len <= bytes.len());
    // A segment that is well-formed on purpose: the frames of the input as records.
    let mut seg = encode_header(1).to_vec();
    for (i, chunk) in bytes.chunks(97).enumerate() {
        seg.extend(encode_frame(&key, "fuzz", 1, i as u64 + 1, chunk).expect("frame"));
    }
    let mut last = 0;
    let mut seen = 0usize;
    let q = parse(&key, "fuzz", 1, &seg, &mut last, &mut |_, plain| {
        let _ = Rec::decode(plain);
        seen += 1;
    });
    assert_eq!(q.bad + q.replayed, 0);
    assert_eq!(seen, bytes.chunks(97).count());
}

/// What `AccountStore::open` found over all segments.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LoadReport {
    pub segments: usize,
    pub good: usize,
    pub bad: usize,
    pub replayed: usize,
    /// Holes in the sequence numbers (see `Parsed::gaps`).
    pub gaps: usize,
    /// Frames that opened but hold no record this version knows.
    pub unknown: usize,
    /// Segments without a valid header.
    pub bad_headers: usize,
    /// The highest sequence number that was read.
    pub last_seq: u64,
}

impl LoadReport {
    /// Something was damaged or moved (not the harmless cut-off tail).
    pub fn altered(&self) -> bool {
        self.bad + self.replayed + self.gaps + self.bad_headers > 0
    }
}

fn segment_name(id: u64) -> String {
    format!("seg-{id:08}.wcs")
}

fn segment_id(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("seg-")?.strip_suffix(".wcs")?;
    (digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())?
}

/// The log of one account, open for appending.
pub struct AccountStore {
    dir: PathBuf,
    account: String,
    key: DataKey,
    segment: u64,
    segment_len: u64,
    seq: u64,
    bytes: u64,
    /// A write failed half way: the file may end in a piece of a frame (see `repair_tail`).
    tail_unsure: bool,
}

/// Faults of the disk for tests: the writes of this thread stop after some bytes, as on a full disk.
#[cfg(test)]
pub mod inject {
    use std::cell::Cell;

    thread_local! {
        static FULL: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// From now on every append of this thread writes only `part` bytes of its frame and fails
    /// like a full disk; `None` ends the fault.
    pub fn full_disk_after(part: Option<usize>) {
        FULL.with(|f| f.set(part));
    }

    pub(super) fn part() -> Option<usize> {
        FULL.with(Cell::get)
    }
}

impl AccountStore {
    /// The segment files of `dir` in order, as (id, path).
    fn segments(dir: &Path) -> Vec<(u64, PathBuf)> {
        let mut v: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let id = segment_id(e.file_name().to_str()?)?;
                e.file_type().ok()?.is_file().then(|| (id, e.path()))
            })
            .collect();
        v.sort();
        v
    }

    /// Reads every segment of `dir` (missing: an empty log), hands the records to
    /// `on_record` in order and opens the log for appending. Cut-off tails are
    /// truncated; leftovers of an interrupted atomic write are removed.
    pub fn open(
        dir: &Path,
        account: &str,
        key: DataKey,
        on_record: &mut dyn FnMut(Rec),
    ) -> std::io::Result<(Self, LoadReport)> {
        let mut report = LoadReport::default();
        let mut last_seq = 0u64;
        let mut tail: Option<(u64, u64, bool)> = None; // id, valid_len, appendable
        let mut bytes_total = 0u64;
        // Counts every name, also a folder that bears a segment's name: a new segment must not
        // collide with it.
        let max_id = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| segment_id(e.file_name().to_str()?))
            .max()
            .unwrap_or(0);
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().to_str().is_some_and(|n| {
                n.rsplit('.')
                    .next()
                    .is_some_and(|e| e.eq_ignore_ascii_case("tmp"))
            }) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        for (id, path) in Self::segments(dir) {
            let Ok(data) = std::fs::read(&path) else {
                report.bad_headers += 1;
                continue;
            };
            report.segments += 1;
            let mut unknown = 0usize;
            let p = parse(
                &key,
                account,
                id,
                &data,
                &mut last_seq,
                &mut |_, plain| match Rec::decode(plain) {
                    Some(r) => on_record(r),
                    None => unknown += 1,
                },
            );
            report.good += p.good;
            report.bad += p.bad;
            report.replayed += p.replayed;
            report.gaps += p.gaps;
            report.unknown += unknown;
            if !p.header_ok && !p.partial_tail {
                report.bad_headers += 1;
            }
            let appendable = p.header_ok && !p.broken;
            if p.header_ok && p.partial_tail {
                // A frame that was cut off by a crash: drop it, keep the rest.
                let f = std::fs::OpenOptions::new().write(true).open(&path)?;
                f.set_len(p.valid_len as u64)?;
            }
            let len = if p.header_ok { p.valid_len as u64 } else { 0 };
            bytes_total += len;
            if !p.header_ok {
                // Empty or foreign: nothing in it is usable.
                let _ = std::fs::remove_file(&path);
                continue;
            }
            tail = Some((id, len, appendable));
        }
        report.last_seq = last_seq;
        let mut store = Self {
            dir: dir.to_path_buf(),
            account: account.to_string(),
            key,
            segment: max_id,
            segment_len: 0,
            seq: last_seq,
            bytes: bytes_total,
            tail_unsure: false,
        };
        match tail {
            Some((id, len, true)) if id == max_id => {
                store.segment = id;
                store.segment_len = len;
            }
            _ => store.start_segment(max_id + 1)?,
        }
        Ok((store, report))
    }

    /// A fresh store in a directory that has no segments yet.
    pub fn create(dir: &Path, account: &str, key: DataKey, last_seq: u64) -> std::io::Result<Self> {
        let mut s = Self {
            dir: dir.to_path_buf(),
            account: account.to_string(),
            key,
            segment: 0,
            segment_len: 0,
            seq: last_seq,
            bytes: 0,
            tail_unsure: false,
        };
        s.start_segment(1)?;
        Ok(s)
    }

    fn start_segment(&mut self, id: u64) -> std::io::Result<()> {
        fsutil::write_private_atomic(&self.dir.join(segment_name(id)), &encode_header(id))?;
        self.segment = id;
        self.segment_len = HEADER_LEN as u64;
        self.bytes += HEADER_LEN as u64;
        Ok(())
    }

    /// Continues the sequence numbers after `seq` when that is higher than the log's own.
    pub fn skip_to(&mut self, seq: u64) {
        self.seq = self.seq.max(seq);
    }

    /// The highest sequence number written or read.
    pub fn last_seq(&self) -> u64 {
        self.seq
    }

    fn frame(&self, rec: &Rec, seq: u64, segment: u64) -> std::io::Result<Vec<u8>> {
        encode_frame(&self.key, &self.account, segment, seq, &rec.encode())
            .ok_or_else(|| std::io::Error::other("a record could not be sealed"))
    }

    /// After a failed write the file may end in a piece of a frame, and the next frame would
    /// follow it: the reader takes such a frame for damage and loses what comes after. The piece
    /// is cut off; when that does not work either, a new segment starts.
    fn repair_tail(&mut self) -> std::io::Result<()> {
        let path = self.dir.join(segment_name(self.segment));
        let cut = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_len(self.segment_len));
        if cut.is_err() {
            self.start_segment(self.segment + 1)?;
        }
        self.tail_unsure = false;
        Ok(())
    }

    /// Appends one record. A new segment starts when this one is full.
    pub fn append(&mut self, rec: &Rec) -> std::io::Result<()> {
        if self.tail_unsure {
            self.repair_tail()?;
        }
        let probe = self.frame(rec, self.seq + 1, self.segment)?;
        if self.segment_len + probe.len() as u64 > SEGMENT_MAX
            && self.segment_len > HEADER_LEN as u64
        {
            self.start_segment(self.segment + 1)?;
        }
        let seq = self.seq + 1;
        let frame = self.frame(rec, seq, self.segment)?;
        let path = self.dir.join(segment_name(self.segment));
        #[cfg(test)]
        if let Some(part) = inject::part() {
            let _ = fsutil::append_private(&path, &frame[..part.min(frame.len())]);
            self.tail_unsure = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "injected: the disk is full",
            ));
        }
        if let Err(e) = fsutil::append_private(&path, &frame) {
            self.tail_unsure = true;
            return Err(e);
        }
        self.seq = seq;
        self.segment_len += frame.len() as u64;
        self.bytes += frame.len() as u64;
        Ok(())
    }

    /// Replaces the whole log by `records`: new segments are written atomically,
    /// then the old ones are removed, oldest first (a crash in between leaves
    /// both; reading them in order gives the same state).
    pub fn rewrite(&mut self, records: &[Rec]) -> std::io::Result<()> {
        let old: Vec<PathBuf> = Self::segments(&self.dir)
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        let mut id = self.segment + 1;
        let mut seq = self.seq;
        let mut content = encode_header(id).to_vec();
        let mut total = 0u64;
        for r in records {
            seq += 1;
            let f = self.frame(r, seq, id)?;
            if content.len() as u64 + f.len() as u64 > SEGMENT_MAX && content.len() > HEADER_LEN {
                fsutil::write_private_atomic(&self.dir.join(segment_name(id)), &content)?;
                total += content.len() as u64;
                id += 1;
                content = encode_header(id).to_vec();
                // The frame was sealed for the old id: seal it again for the new one.
                let f = self.frame(r, seq, id)?;
                content.extend_from_slice(&f);
            } else {
                content.extend_from_slice(&f);
            }
        }
        fsutil::write_private_atomic(&self.dir.join(segment_name(id)), &content)?;
        total += content.len() as u64;
        for p in old {
            // Zeroed first: the dropped records are not left in the free blocks (best effort).
            crate::core::shred::remove_file(&p)?;
        }
        self.segment = id;
        self.segment_len = content.len() as u64;
        self.seq = seq;
        self.bytes = total;
        Ok(())
    }

    /// Flushes the appended bytes to the disk.
    pub fn sync(&self) -> std::io::Result<()> {
        let f = std::fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join(segment_name(self.segment)))?;
        f.sync_all()
    }
}

impl std::fmt::Debug for AccountStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountStore")
            .field("segment", &self.segment)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cache::record::CachedMsg;
    use crate::core::settings::temp_dir;

    fn key() -> DataKey {
        DataKey::generate().unwrap()
    }

    fn msgs(id: &str, text: &str) -> Rec {
        Rec::Msgs {
            list: vec![CachedMsg {
                id: id.into(),
                conv: "c".into(),
                sender: "Ada".into(),
                sender_id: None,
                text: text.into(),
                sent_ms: 5,
                seen_ms: 5,
                attachments: vec![],
                from_me: false,
                edited: false,
                mentions_me: false,
            }],
        }
    }

    fn read(dir: &Path, account: &str, k: &DataKey) -> (Vec<Rec>, LoadReport) {
        let mut v = Vec::new();
        let (_, r) = AccountStore::open(dir, account, k.clone(), &mut |r| v.push(r)).unwrap();
        (v, r)
    }

    fn seg1(dir: &Path) -> PathBuf {
        dir.join(segment_name(1))
    }

    fn filled(dir: &Path, k: &DataKey, n: usize) -> Vec<Rec> {
        let mut s = AccountStore::create(dir, "acct", k.clone(), 0).unwrap();
        let recs: Vec<Rec> = (0..n)
            .map(|i| msgs(&i.to_string(), &format!("text {i}")))
            .collect();
        for r in &recs {
            s.append(r).unwrap();
        }
        recs
    }

    #[test]
    fn records_round_trip_in_order() {
        let (dir, k) = (temp_dir("seg-round"), key());
        let recs = filled(&dir, &k, 20);
        let (back, report) = read(&dir, "acct", &k);
        assert_eq!(back, recs);
        assert_eq!((report.good, report.last_seq), (20, 20));
        assert!(!report.altered());
    }

    #[test]
    fn the_files_are_private_and_hold_no_plain_text() {
        let (dir, k) = (temp_dir("seg-private"), key());
        filled(&dir, &k, 3);
        let raw = std::fs::read(seg1(&dir)).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"text 1" || w == b"\"msgs\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(seg1(&dir)).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn every_flipped_byte_is_noticed() {
        let (dir, k) = (temp_dir("seg-flip"), key());
        filled(&dir, &k, 3);
        let raw = std::fs::read(seg1(&dir)).unwrap();
        for i in HEADER_LEN..raw.len() {
            let mut bad = raw.clone();
            bad[i] ^= 0x01;
            let mut last = 0;
            let mut n = 0;
            let p = parse(&k, "acct", 1, &bad, &mut last, &mut |_, _| n += 1);
            // The damaged frame never gives a record; the others are not more than 2.
            assert!(n <= 2, "byte {i}: {p:?}");
            assert!(p.bad + p.replayed > 0 || p.partial_tail, "byte {i}: {p:?}");
        }
    }

    #[test]
    fn a_frame_of_another_account_does_not_open_even_under_the_same_key() {
        let (a, b, k) = (temp_dir("seg-swap-a"), temp_dir("seg-swap-b"), key());
        let mut sa = AccountStore::create(&a, "alice", k.clone(), 0).unwrap();
        sa.append(&msgs("1", "secret")).unwrap();
        drop(sa);
        std::fs::copy(seg1(&a), seg1(&b)).unwrap();
        let (recs, report) = read(&b, "bob", &k);
        assert!(recs.is_empty());
        assert_eq!((report.good, report.bad), (0, 1));
    }

    #[test]
    fn frames_swapped_inside_a_log_and_a_renamed_segment_are_refused() {
        let (dir, k) = (temp_dir("seg-order"), key());
        filled(&dir, &k, 3);
        let raw = std::fs::read(seg1(&dir)).unwrap();
        // The three frames have the same length here: swap the first two.
        let flen = (raw.len() - HEADER_LEN) / 3;
        let mut swapped = raw[..HEADER_LEN].to_vec();
        swapped.extend_from_slice(&raw[HEADER_LEN + flen..HEADER_LEN + 2 * flen]);
        swapped.extend_from_slice(&raw[HEADER_LEN..HEADER_LEN + flen]);
        swapped.extend_from_slice(&raw[HEADER_LEN + 2 * flen..]);
        let mut last = 0;
        let mut seqs = Vec::new();
        let p = parse(&k, "acct", 1, &swapped, &mut last, &mut |s, _| seqs.push(s));
        assert_eq!(seqs, [2, 3]);
        assert_eq!(p.replayed, 1);
        // The same bytes as another segment id: the header says 1.
        let mut last = 0;
        assert!(!parse(&k, "acct", 2, &raw, &mut last, &mut |_, _| {}).header_ok);
    }

    #[test]
    fn an_old_version_of_a_record_put_back_is_not_taken() {
        let (dir, k) = (temp_dir("seg-rollback"), key());
        let mut s = AccountStore::create(&dir, "acct", k.clone(), 0).unwrap();
        s.append(&msgs("1", "version-one")).unwrap();
        let after_first = std::fs::read(seg1(&dir)).unwrap();
        s.append(&msgs("1", "version-two")).unwrap();
        s.append(&msgs("2", "other-texts")).unwrap();
        drop(s);
        let full = std::fs::read(seg1(&dir)).unwrap();
        // Replace the second frame by a copy of the first.
        let first = &after_first[HEADER_LEN..];
        let second_len = (full.len() - after_first.len()) / 2;
        let mut forged = after_first.clone();
        forged.extend_from_slice(first);
        forged.extend_from_slice(&full[after_first.len() + second_len..]);
        std::fs::write(seg1(&dir), forged).unwrap();
        let (recs, report) = read(&dir, "acct", &k);
        assert_eq!(report.replayed, 1);
        assert!(report.altered());
        assert_eq!(recs.len(), 2, "version one and the other message");
    }

    #[test]
    fn a_cut_off_last_frame_is_ignored_and_the_writer_continues_cleanly() {
        let (dir, k) = (temp_dir("seg-cut"), key());
        filled(&dir, &k, 3);
        let raw = std::fs::read(seg1(&dir)).unwrap();
        for cut in [1usize, 7, 40, 60] {
            std::fs::write(seg1(&dir), &raw[..raw.len() - cut]).unwrap();
            let mut v = Vec::new();
            let (mut s, report) =
                AccountStore::open(&dir, "acct", k.clone(), &mut |r| v.push(r)).unwrap();
            assert_eq!(v.len(), 2, "cut {cut}");
            assert!(!report.altered(), "a crash is not tampering");
            s.append(&msgs("9", "after the crash")).unwrap();
            drop(s);
            let (back, report) = read(&dir, "acct", &k);
            assert_eq!(back.len(), 3);
            assert!(!report.altered());
            std::fs::write(seg1(&dir), &raw).unwrap();
        }
    }

    #[test]
    fn a_wrong_key_reads_nothing() {
        let (dir, k) = (temp_dir("seg-wrongkey"), key());
        filled(&dir, &k, 3);
        let (recs, report) = read(&dir, "acct", &key());
        assert!(recs.is_empty());
        assert_eq!((report.good, report.bad), (0, 3));
    }

    #[test]
    fn damage_in_the_middle_costs_one_frame_only() {
        let (dir, k) = (temp_dir("seg-damage"), key());
        filled(&dir, &k, 5);
        let mut raw = std::fs::read(seg1(&dir)).unwrap();
        let flen = (raw.len() - HEADER_LEN) / 5;
        raw[HEADER_LEN + 2 * flen + 50] ^= 0xff;
        std::fs::write(seg1(&dir), raw).unwrap();
        let (recs, report) = read(&dir, "acct", &k);
        assert_eq!((recs.len(), report.bad), (4, 1));
        assert!(report.altered());
    }

    #[test]
    fn a_broken_length_stops_reading_and_the_writer_starts_a_new_segment() {
        let (dir, k) = (temp_dir("seg-length"), key());
        filled(&dir, &k, 3);
        let mut raw = std::fs::read(seg1(&dir)).unwrap();
        let flen = (raw.len() - HEADER_LEN) / 3;
        raw[HEADER_LEN + flen + 8..HEADER_LEN + flen + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(seg1(&dir), raw).unwrap();
        let mut v = Vec::new();
        let (mut s, report) =
            AccountStore::open(&dir, "acct", k.clone(), &mut |r| v.push(r)).unwrap();
        assert_eq!(v.len(), 1);
        assert!(report.altered());
        s.append(&msgs("9", "new")).unwrap();
        assert!(dir.join(segment_name(2)).exists());
    }

    #[test]
    fn a_log_rolls_over_and_a_rewrite_keeps_only_what_it_is_given() {
        let (dir, k) = (temp_dir("seg-rewrite"), key());
        let mut s = AccountStore::create(&dir, "acct", k.clone(), 0).unwrap();
        let big = "x".repeat(900_000);
        for i in 0..20 {
            s.append(&msgs(&i.to_string(), &big)).unwrap();
        }
        assert!(AccountStore::segments(&dir).len() >= 2);
        let live = vec![msgs("3", "kept")];
        s.rewrite(&live).unwrap();
        assert_eq!(AccountStore::segments(&dir).len(), 1);
        s.append(&msgs("4", "later")).unwrap();
        drop(s);
        let (back, report) = read(&dir, "acct", &k);
        assert_eq!(back.len(), 2);
        assert!(!report.altered());
        assert!(report.last_seq > 20, "sequence numbers never go back");
    }

    #[test]
    fn leftovers_of_an_interrupted_write_and_empty_segments_are_cleaned_up() {
        let (dir, k) = (temp_dir("seg-leftover"), key());
        filled(&dir, &k, 1);
        std::fs::write(dir.join("seg-00000002.wcs.1-1.tmp"), b"junk").unwrap();
        std::fs::write(dir.join(segment_name(2)), b"").unwrap();
        let (back, _) = read(&dir, "acct", &k);
        assert_eq!(back.len(), 1);
        assert!(!dir.join("seg-00000002.wcs.1-1.tmp").exists());
    }

    #[test]
    fn unknown_record_kinds_are_counted_not_fatal() {
        let (dir, k) = (temp_dir("seg-unknown"), key());
        let mut content = encode_header(1).to_vec();
        content.extend(encode_frame(&k, "acct", 1, 1, b"\x01{\"t\":\"draft\"}").unwrap());
        content.extend(encode_frame(&k, "acct", 1, 2, &msgs("1", "x").encode()).unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(seg1(&dir), content).unwrap();
        let (back, report) = read(&dir, "acct", &k);
        assert_eq!((back.len(), report.unknown), (1, 1));
    }
}
