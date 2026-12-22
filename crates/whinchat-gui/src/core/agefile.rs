//! Files in the age v1 format (<https://age-encryption.org/v1>), passphrase mode only: the
//! header `age-encryption.org/v1`, one `scrypt` stanza, the header MAC, and the payload in
//! 64 KiB ChaCha20-Poly1305 chunks. A file made here opens with the `age` tool
//! (`age -d file`), and a passphrase file made by that tool opens here.
//!
//! Written by hand because the `age` crate is not in the dependency tree; it uses only
//! `RustCrypto` parts that are (ChaCha20-Poly1305, HKDF, HMAC, SHA-256, PBKDF2). scrypt is
//! written here as well (RFC 7914, `r = 8`, `p = 1`, the parameters age uses).
//!
//! Reading is strict and bounded: the header is at most [`MAX_HEADER`] bytes, a work factor
//! above the caller's limit is refused **before** any key is derived (a hostile file cannot
//! make the reader compute for minutes or allocate gigabytes), the scrypt memory is allocated
//! with a fallible call, every chunk is authenticated, a file that ends early or has bytes
//! after its last chunk is refused. Passphrases, keys and the scrypt memory are wiped when
//! they are dropped.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

/// The first line of every age file.
pub const MAGIC: &[u8] = b"age-encryption.org/v1";
/// The work factor of a new file: 2^17, 128 MiB of memory and about half a second. A fixed
/// value (not measured on this computer), so a file made on a fast one opens on a small one.
/// Files made before used 2^18 (256 MiB, `age`'s own default); they open without a question.
pub const ENCRYPT_LOG_N: u8 = 17;
/// The most a file may ask for when it is read: 2^22 is 4 GiB of memory (age's own limit).
pub const MAX_LOG_N: u8 = 22;
/// An import opens a file up to this factor without asking: 2^18 is 256 MiB.
pub const QUIET_LOG_N: u8 = 18;
/// Above [`QUIET_LOG_N`] the person is asked first; above this an import refuses the file
/// before any key is derived: 2^20 is 1 GiB.
pub const IMPORT_MAX_LOG_N: u8 = 20;

/// The memory scrypt needs for a work factor, in MiB (`1024 * 2^log_n` bytes).
pub fn memory_mib(log_n: u8) -> u64 {
    (1u64 << log_n.min(63)) >> 10
}

/// What an import does with a file of this work factor: `0` opens it without a question,
/// `-1` refuses it, any other number is the MiB the person is asked to allow.
pub fn import_cost(log_n: u8) -> i64 {
    match log_n {
        n if n <= QUIET_LOG_N => 0,
        n if n <= IMPORT_MAX_LOG_N => memory_mib(n) as i64,
        _ => -1,
    }
}

/// The work factor an import allows: [`IMPORT_MAX_LOG_N`] once the person agreed to the cost,
/// else [`QUIET_LOG_N`].
pub fn import_limit(cost_agreed: bool) -> u8 {
    if cost_agreed {
        IMPORT_MAX_LOG_N
    } else {
        QUIET_LOG_N
    }
}
/// A header (all lines up to the MAC line) longer than this is refused; ours is about 200 bytes.
pub const MAX_HEADER: usize = 4096;
/// Plain text per chunk.
pub const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
/// A passphrase on its way into this module: printed as nothing, wiped when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Passphrase(Zeroizing<String>);

impl Passphrase {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passphrase")
    }
}

/// A passphrase of at least this many characters; a longer one than [`MAX_PASSPHRASE_BYTES`] is refused.
pub const MIN_PASSPHRASE_CHARS: usize = 12;
pub const MAX_PASSPHRASE_BYTES: usize = 1024;

/// Why a file was not made or not opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Does not start like an age file.
    NotAge,
    /// An age file this reader does not handle (other recipients, other stanza).
    Unsupported,
    /// The header is malformed.
    BadHeader,
    /// The file asks for more work than the limit.
    WorkFactor,
    /// The passphrase does not open it (or the header was changed).
    WrongPassphrase,
    /// The payload fails authentication, ends early, or has extra bytes.
    Corrupt,
    /// More than the caller's limit of plain text, or of file.
    TooBig,
    /// Empty, too short or too long for a new file.
    WeakPassphrase,
    /// No random numbers, or not enough memory for the work factor.
    Resources,
}

/// Whether the bytes start like an age file (the magic and a line end).
pub fn is_age(data: &[u8]) -> bool {
    data.len() > MAGIC.len() && data.starts_with(MAGIC) && data[MAGIC.len()] == b'\n'
}

/// How strong a passphrase is for the hint of the dialog: `0` empty, `1` too short, `2` long
/// enough, `3` long and mixed (four kinds of characters or 20 characters). Length is what counts;
/// the core refuses everything below [`MIN_PASSPHRASE_CHARS`].
pub fn strength(passphrase: &str) -> u8 {
    let n = passphrase.chars().count();
    if n == 0 {
        return 0;
    }
    if n < MIN_PASSPHRASE_CHARS {
        return 1;
    }
    let kinds = [
        passphrase.chars().any(char::is_lowercase),
        passphrase.chars().any(char::is_uppercase),
        passphrase.chars().any(|c| c.is_ascii_digit()),
        passphrase.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|k| **k)
    .count();
    if n >= 20 || kinds >= 4 { 3 } else { 2 }
}

fn check_passphrase(p: &str) -> Result<(), Error> {
    if p.chars().count() < MIN_PASSPHRASE_CHARS || p.len() > MAX_PASSPHRASE_BYTES {
        return Err(Error::WeakPassphrase);
    }
    Ok(())
}

// ---- scrypt (RFC 7914) ----

fn salsa20_8(b: &mut [u32; 16]) {
    let mut x = *b;
    macro_rules! qr {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$b] ^= x[$a].wrapping_add(x[$d]).rotate_left(7);
            x[$c] ^= x[$b].wrapping_add(x[$a]).rotate_left(9);
            x[$d] ^= x[$c].wrapping_add(x[$b]).rotate_left(13);
            x[$a] ^= x[$d].wrapping_add(x[$c]).rotate_left(18);
        };
    }
    for _ in 0..4 {
        qr!(0, 4, 8, 12);
        qr!(5, 9, 13, 1);
        qr!(10, 14, 2, 6);
        qr!(15, 3, 7, 11);
        qr!(0, 1, 2, 3);
        qr!(5, 6, 7, 4);
        qr!(10, 11, 8, 9);
        qr!(15, 12, 13, 14);
    }
    for (o, v) in b.iter_mut().zip(x) {
        *o = o.wrapping_add(v);
    }
}

/// `BlockMix` with `r = 8`: 32 blocks of 16 words (1024 bytes... 128 * r) in and out.
const R: usize = 8;
const WORDS: usize = 32 * R;

fn block_mix(input: &[u32; WORDS], output: &mut [u32; WORDS]) {
    let mut x = [0u32; 16];
    x.copy_from_slice(&input[(2 * R - 1) * 16..2 * R * 16]);
    for i in 0..2 * R {
        for (k, v) in x.iter_mut().enumerate() {
            *v ^= input[i * 16 + k];
        }
        salsa20_8(&mut x);
        // Even blocks go to the first half, odd ones to the second.
        let at = if i % 2 == 0 { i / 2 } else { R + i / 2 };
        output[at * 16..(at + 1) * 16].copy_from_slice(&x);
    }
    x.zeroize();
}

/// scrypt with `r = 8`, `p = 1` and `N = 2^log_n`. Memory: `1024 * N` bytes, allocated with a
/// call that can fail.
fn scrypt(password: &[u8], salt: &[u8], log_n: u8, out: &mut [u8]) -> Result<(), Error> {
    if !(1..=MAX_LOG_N).contains(&log_n) {
        return Err(Error::WorkFactor);
    }
    let n = 1usize << log_n;
    let mut b = Zeroizing::new([0u8; 4 * WORDS]);
    pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, 1, &mut b[..]);
    let mut x = Zeroizing::new([0u32; WORDS]);
    for (w, c) in x.iter_mut().zip(b[..].as_chunks::<4>().0) {
        *w = u32::from_le_bytes(*c);
    }
    let mut v: Vec<u32> = Vec::new();
    v.try_reserve_exact(n * WORDS)
        .map_err(|_| Error::Resources)?;
    let mut y = Zeroizing::new([0u32; WORDS]);
    for _ in 0..n {
        v.extend_from_slice(&x[..]);
        block_mix(&x, &mut y);
        std::mem::swap(&mut *x, &mut *y);
    }
    for _ in 0..n {
        // Integerify: the first word of the last 64-byte block; N is at most 2^22.
        let j = (x[(2 * R - 1) * 16] as usize) & (n - 1);
        for (w, s) in x.iter_mut().zip(&v[j * WORDS..(j + 1) * WORDS]) {
            *w ^= *s;
        }
        block_mix(&x, &mut y);
        std::mem::swap(&mut *x, &mut *y);
    }
    v.zeroize();
    for (c, w) in b[..].as_chunks_mut::<4>().0.iter_mut().zip(x.iter()) {
        *c = w.to_le_bytes();
    }
    pbkdf2::pbkdf2_hmac::<Sha256>(password, &b[..], 1, out);
    Ok(())
}

// ---- age ----

fn hkdf32(salt: &[u8], ikm: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut okm = Zeroizing::new([0u8; 32]);
    // 32 bytes is far below the limit of HKDF-SHA256, so this cannot fail.
    let _ = Hkdf::<Sha256>::new((!salt.is_empty()).then_some(salt), ikm).expand(info, &mut okm[..]);
    okm
}

fn wrap_key(passphrase: &str, salt: &[u8; 16], log_n: u8) -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut label = Zeroizing::new(Vec::with_capacity(44));
    label.extend_from_slice(b"age-encryption.org/v1/scrypt");
    label.extend_from_slice(salt);
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt(passphrase.as_bytes(), &label, log_n, &mut key[..])?;
    Ok(key)
}

fn header_mac(file_key: &[u8; 16], header: &[u8]) -> Hmac<Sha256> {
    let key = hkdf32(&[], file_key, b"header");
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&key[..])
        .expect("HMAC takes any key length");
    mac.update(header);
    mac
}

fn cipher_of(key: &[u8]) -> ChaCha20Poly1305 {
    // Every caller passes 32 bytes.
    ChaCha20Poly1305::new_from_slice(key).expect("a 32 byte key")
}

/// The nonce of the key wrap: twelve zero bytes.
fn zero_nonce() -> Nonce {
    Nonce::from([0u8; 12])
}

fn chunk_nonce(counter: u64, last: bool) -> Nonce {
    let mut n = [0u8; 12];
    n[3..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = u8::from(last);
    Nonce::from(n)
}

/// Encrypts `plain` with the passphrase: work factor [`ENCRYPT_LOG_N`], random salt, key and
/// nonce.
pub fn encrypt(plain: &[u8], passphrase: &str) -> Result<Vec<u8>, Error> {
    let (mut salt, mut file_key, mut nonce) = ([0u8; 16], [0u8; 16], [0u8; 16]);
    getrandom::fill(&mut salt).map_err(|_| Error::Resources)?;
    getrandom::fill(&mut file_key).map_err(|_| Error::Resources)?;
    getrandom::fill(&mut nonce).map_err(|_| Error::Resources)?;
    // The tests run unoptimised, where 2^17 takes many seconds: they use a small factor.
    let log_n = if cfg!(test) { 8 } else { ENCRYPT_LOG_N };
    let out = encrypt_with(plain, passphrase, log_n, &salt, &file_key, &nonce);
    file_key.zeroize();
    out
}

/// [`encrypt`] with every random value and the work factor given (for the tests, which need
/// a cheap factor and fixed values).
pub fn encrypt_with(
    plain: &[u8],
    passphrase: &str,
    log_n: u8,
    salt: &[u8; 16],
    file_key: &[u8; 16],
    payload_nonce: &[u8; 16],
) -> Result<Vec<u8>, Error> {
    check_passphrase(passphrase)?;
    let wrap = wrap_key(passphrase, salt, log_n)?;
    let wrapped = cipher_of(&wrap[..])
        .encrypt(&zero_nonce(), file_key.as_slice())
        .map_err(|_| Error::Corrupt)?;
    let mut out = Vec::with_capacity(plain.len() + plain.len() / CHUNK * TAG + 512);
    out.extend_from_slice(MAGIC);
    out.push(b'\n');
    out.extend_from_slice(format!("-> scrypt {} {log_n}\n", B64.encode(salt)).as_bytes());
    out.extend_from_slice(B64.encode(&wrapped).as_bytes());
    out.extend_from_slice(b"\n---");
    let mac = header_mac(file_key, &out).finalize().into_bytes();
    out.extend_from_slice(format!(" {}\n", B64.encode(mac)).as_bytes());
    out.extend_from_slice(payload_nonce);
    let key = hkdf32(payload_nonce, file_key, b"payload");
    let cipher = cipher_of(&key[..]);
    let chunks: Vec<&[u8]> = if plain.is_empty() {
        vec![&[][..]]
    } else {
        plain.chunks(CHUNK).collect()
    };
    for (i, c) in chunks.iter().enumerate() {
        let sealed = cipher
            .encrypt(&chunk_nonce(i as u64, i + 1 == chunks.len()), *c)
            .map_err(|_| Error::Corrupt)?;
        out.extend_from_slice(&sealed);
    }
    Ok(out)
}

/// What the header of a passphrase file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub salt: [u8; 16],
    pub log_n: u8,
    /// The wrapped file key (32 bytes).
    pub wrapped: [u8; 32],
    /// The MAC of the header.
    pub mac: [u8; 32],
    /// The bytes the MAC covers: from the magic through `---`.
    pub signed: usize,
    /// Where the payload (nonce, chunks) starts.
    pub body: usize,
}

fn line<'a>(data: &'a [u8], at: &mut usize) -> Result<&'a [u8], Error> {
    let rest = &data[*at..];
    let end = rest
        .iter()
        .take(MAX_HEADER + 1)
        .position(|b| *b == b'\n')
        .ok_or(Error::BadHeader)?;
    *at += end + 1;
    Ok(&rest[..end])
}

fn b64_exact<const N: usize>(text: &[u8]) -> Result<[u8; N], Error> {
    let bytes = B64.decode(text).map_err(|_| Error::BadHeader)?;
    bytes.try_into().map_err(|_| Error::BadHeader)
}

/// Reads and checks the header of a passphrase file: exactly one `scrypt` stanza, a salt of 16
/// bytes, a work factor of one or two digits, a body of 32 bytes. Does no key work.
pub fn parse_header(data: &[u8]) -> Result<Header, Error> {
    if !is_age(data) {
        return Err(Error::NotAge);
    }
    let mut at = 0;
    let first = line(data, &mut at)?;
    if first != MAGIC {
        return Err(Error::NotAge);
    }
    let stanza = line(data, &mut at)?;
    let Some(args) = stanza.strip_prefix(b"-> ") else {
        return Err(Error::BadHeader);
    };
    let mut parts = args.split(|b| *b == b' ');
    if parts.next() != Some(b"scrypt") {
        // Another recipient type (x25519, ssh, plugins): not a passphrase file.
        return Err(Error::Unsupported);
    }
    let (Some(salt), Some(n), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::BadHeader);
    };
    let salt: [u8; 16] = b64_exact(salt)?;
    let digits_ok = !n.is_empty()
        && n.len() <= 2
        && n.iter().all(u8::is_ascii_digit)
        && (n.len() == 1 || n[0] != b'0');
    if !digits_ok {
        return Err(Error::BadHeader);
    }
    let log_n: u8 = std::str::from_utf8(n)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::BadHeader)?;
    if log_n == 0 {
        return Err(Error::BadHeader);
    }
    // The body: lines of base64 up to a short line; ours is 43 characters on one line.
    let body = line(data, &mut at)?;
    if body.len() >= 64 {
        return Err(Error::Unsupported);
    }
    let wrapped: [u8; 32] = b64_exact(body)?;
    let signed = at + 3;
    let footer = line(data, &mut at)?;
    let Some(mac) = footer.strip_prefix(b"--- ") else {
        return Err(Error::BadHeader);
    };
    Ok(Header {
        salt,
        log_n,
        wrapped,
        mac: b64_exact(mac)?,
        signed,
        body: at,
    })
}

/// Opens a passphrase file. `max_log_n` is the most work the caller allows, `max_plain` the
/// most plain text. The plain text is wiped when dropped.
pub fn decrypt(
    data: &[u8],
    passphrase: &str,
    max_log_n: u8,
    max_plain: usize,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let h = parse_header(data)?;
    if h.log_n > max_log_n.min(MAX_LOG_N) {
        return Err(Error::WorkFactor);
    }
    let payload = &data[h.body..];
    if payload.len() < 16 + TAG {
        return Err(Error::Corrupt);
    }
    // The size is known before any work: chunks of CHUNK + TAG, the last one shorter.
    let sealed_total = payload.len() - 16;
    let chunks = sealed_total.div_ceil(CHUNK + TAG);
    if sealed_total - chunks * TAG > max_plain {
        return Err(Error::TooBig);
    }
    let wrap = wrap_key(passphrase, &h.salt, h.log_n)?;
    let file_key: Zeroizing<Vec<u8>> = Zeroizing::new(
        cipher_of(&wrap[..])
            .decrypt(&zero_nonce(), h.wrapped.as_slice())
            .map_err(|_| Error::WrongPassphrase)?,
    );
    let file_key: [u8; 16] = file_key[..].try_into().map_err(|_| Error::BadHeader)?;
    // The key opened, so the header MAC is checked: a changed header is not a wrong passphrase.
    header_mac(&file_key, &data[..h.signed])
        .verify_slice(&h.mac)
        .map_err(|_| Error::Corrupt)?;
    let key = hkdf32(&payload[..16], &file_key, b"payload");
    let cipher = cipher_of(&key[..]);
    let mut plain = Zeroizing::new(Vec::with_capacity(sealed_total));
    for (i, chunk) in payload[16..].chunks(CHUNK + TAG).enumerate() {
        let last = i + 1 == chunks;
        let opened = cipher
            .decrypt(
                &chunk_nonce(i as u64, last),
                Payload {
                    msg: chunk,
                    aad: &[],
                },
            )
            .map_err(|_| Error::Corrupt)?;
        // An empty last chunk is only for an empty file.
        if last && opened.is_empty() && i > 0 {
            return Err(Error::Corrupt);
        }
        plain.extend_from_slice(&opened);
        let mut opened = opened;
        opened.zeroize();
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "correct horse battery staple";
    const SALT: [u8; 16] = [7; 16];
    const KEY: [u8; 16] = [9; 16];
    const NONCE: [u8; 16] = [5; 16];
    /// A cheap work factor for the many tests; the real one is [`ENCRYPT_LOG_N`].
    const FAST: u8 = 6;

    fn seal(plain: &[u8]) -> Vec<u8> {
        encrypt_with(plain, PASS, FAST, &SALT, &KEY, &NONCE).unwrap()
    }

    fn open(data: &[u8]) -> Result<Vec<u8>, Error> {
        decrypt(data, PASS, MAX_LOG_N, 1 << 30).map(|p| p.to_vec())
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn scrypt_matches_the_reference_values() {
        // Made with OpenSSL's scrypt (r = 8, p = 1); the third is RFC 7914's vector.
        for (pw, salt, log_n, len, want) in [
            (
                &b""[..],
                &b""[..],
                4,
                64,
                "e2b1883717d879f495cb7d86aa1eb8697e724978e8fc819881b007fbba2cf86bfb90a4f560643a55df2464cfc75ddd4fa6e88c3a669a3bfd1078e647adfb56ae",
            ),
            (
                b"password",
                b"NaCl",
                10,
                64,
                "27b418c674c769d12501fbb1f53bac32df6514c0f28d043872b148b348961a79057a6861cc3553246aa0ddb63bc074450b924022547a799538d603396835dd62",
            ),
            (
                b"pleaseletmein",
                b"SodiumChloride",
                14,
                64,
                "7023bdcb3afd7348461c06cd81fd38ebfda8fbba904f8e3ea9b543f6545da1f2d5432955613f0fcf62d49705242a9af9e61e85dc0d651e40dfcf017b45575887",
            ),
            (
                b"whinchat",
                b"s",
                6,
                32,
                "7cbcbe51c738fb6ea7d369df98d07ccccd0f0ef661aede3d926ae95a755c9eb4",
            ),
        ] {
            let mut out = vec![0u8; len];
            scrypt(pw, salt, log_n, &mut out).unwrap();
            assert_eq!(hex(&out), want, "log_n {log_n}");
        }
        let mut out = [0u8; 8];
        for bad in [0, MAX_LOG_N + 1, 255] {
            assert_eq!(scrypt(b"x", b"y", bad, &mut out), Err(Error::WorkFactor));
        }
    }

    /// A file made by the code before this one, which used [`QUIET_LOG_N`] (2^18, 256 MiB) for
    /// every new file: generated here with those parameters and a synthetic passphrase. It opens
    /// without a question at the real factor (the slow derivation is the point of the test).
    #[test]
    fn a_file_made_with_the_former_work_factor_opens_without_asking() {
        const FORMER_ENCRYPT_LOG_N: u8 = 18;
        let old = encrypt_with(
            b"{\"format\":\"whinchat-settings\"}",
            PASS,
            FORMER_ENCRYPT_LOG_N,
            &SALT,
            &KEY,
            &NONCE,
        )
        .unwrap();
        let log_n = parse_header(&old).unwrap().log_n;
        assert_eq!(
            import_cost(log_n),
            0,
            "no question for the former own files"
        );
        let plain = decrypt(&old, PASS, import_limit(false), 1 << 20).unwrap();
        assert_eq!(&plain[..], b"{\"format\":\"whinchat-settings\"}");
    }

    #[test]
    fn the_file_has_the_age_layout() {
        let data = seal(b"hello");
        let text = String::from_utf8_lossy(&data[..110]).to_string();
        assert!(
            text.starts_with("age-encryption.org/v1\n-> scrypt "),
            "{text}"
        );
        let h = parse_header(&data).unwrap();
        assert_eq!((h.salt, h.log_n), (SALT, FAST));
        // header + 16 byte nonce + 5 bytes + tag
        assert_eq!(data.len() - h.body, 16 + 5 + 16);
        assert!(is_age(&data) && !is_age(b"age-encryption.org/v1") && !is_age(b"{}"));
        // The plain text is not in it, and two files of the same text differ.
        assert!(!data.windows(5).any(|w| w == b"hello"));
        let (a, b) = (encrypt(b"x", PASS).unwrap(), encrypt(b"x", PASS).unwrap());
        assert_ne!(a, b, "a new salt, key and nonce every time");
        assert_eq!(
            parse_header(&a).unwrap().log_n,
            8,
            "the small factor of the tests"
        );
        // Bounded both ways: not weaker than 128 MiB, and never a file that would need a question.
        const { assert!(ENCRYPT_LOG_N >= 17 && ENCRYPT_LOG_N <= QUIET_LOG_N) };
    }

    #[test]
    fn every_size_round_trips_across_the_chunk_borders() {
        for n in [
            0,
            1,
            15,
            16,
            17,
            CHUNK - 1,
            CHUNK,
            CHUNK + 1,
            2 * CHUNK,
            2 * CHUNK + 1,
            3 * CHUNK - 5,
        ] {
            let plain: Vec<u8> = (0..n).map(|i| (i * 31 % 251) as u8).collect();
            let data = seal(&plain);
            let chunks = n.div_ceil(CHUNK).max(1);
            assert_eq!(
                data.len(),
                parse_header(&data).unwrap().body + 16 + n + chunks * TAG,
                "n {n}"
            );
            assert_eq!(open(&data).unwrap(), plain, "n {n}");
        }
    }

    #[test]
    fn a_wrong_passphrase_opens_nothing() {
        let data = seal(b"secret settings");
        for wrong in [
            "correct horse battery stapl",
            "Correct horse battery staple",
            "",
            " ",
            &"x".repeat(5000),
        ] {
            assert_eq!(
                decrypt(&data, wrong, MAX_LOG_N, 1 << 20).map(|_| ()),
                Err(Error::WrongPassphrase),
                "{wrong:?}"
            );
        }
    }

    #[test]
    fn every_truncation_is_refused() {
        let data = seal(&[7u8; 100]);
        for cut in 0..data.len() {
            assert!(open(&data[..cut]).is_err(), "cut at {cut}");
        }
        // A big file cut at the chunk border: the missing last-chunk flag is noticed.
        let plain = vec![1u8; 2 * CHUNK + 10];
        let data = seal(&plain);
        let body = parse_header(&data).unwrap().body + 16;
        for cut in [body + CHUNK + TAG, body + 2 * (CHUNK + TAG), data.len() - 1] {
            assert_eq!(open(&data[..cut]), Err(Error::Corrupt), "cut at {cut}");
        }
    }

    #[test]
    fn every_flipped_bit_is_refused() {
        let data = seal(b"settings that must not change silently");
        for at in 0..data.len() {
            for bit in 0..8 {
                let mut t = data.clone();
                t[at] ^= 1 << bit;
                // A flipped work factor digit may ask for more work than the file made; keep the
                // test cheap with a limit just above the real one.
                let r = decrypt(&t, PASS, FAST + 2, 1 << 20);
                assert!(r.is_err(), "byte {at} bit {bit} was not noticed");
            }
        }
    }

    #[test]
    fn extra_bytes_and_swapped_chunks_are_refused() {
        let plain = vec![3u8; 3 * CHUNK];
        let data = seal(&plain);
        let mut t = data.clone();
        t.push(0);
        assert!(open(&t).is_err(), "a byte after the last chunk");
        let mut t = data.clone();
        t.extend_from_slice(&[0u8; TAG]);
        assert!(open(&t).is_err(), "an empty chunk after the last");
        let body = parse_header(&data).unwrap().body + 16;
        let step = CHUNK + TAG;
        let mut t = data.clone();
        let (a, b) = (
            t[body..body + step].to_vec(),
            t[body + step..body + 2 * step].to_vec(),
        );
        t[body..body + step].copy_from_slice(&b);
        t[body + step..body + 2 * step].copy_from_slice(&a);
        assert!(open(&t).is_err(), "swapped chunks");
    }

    #[test]
    fn a_work_factor_over_the_limit_is_refused_before_any_work() {
        let data = seal(b"x");
        let h = parse_header(&data).unwrap();
        let with_n = |n: &str| {
            let text = String::from_utf8_lossy(&data[..h.signed]).to_string();
            let mut t = text
                .replacen(&format!(" {FAST}\n"), &format!(" {n}\n"), 1)
                .into_bytes();
            t.extend_from_slice(&data[h.signed..]);
            t
        };
        let started = std::time::Instant::now();
        for n in ["23", "30", "99", "22"] {
            let t = with_n(n);
            // 22 is within the format but over the limit given here.
            assert_eq!(
                decrypt(&t, PASS, 20, 1 << 20).map(|_| ()),
                Err(Error::WorkFactor),
                "{n}"
            );
        }
        for n in ["0", "00", "07", "+8", "-1", "", "100", "1e1", "6 ", "x"] {
            let r = parse_header(&with_n(n));
            assert!(r.is_err(), "{n:?}: {r:?}");
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "refusing must not compute"
        );
        // The hard limit holds even when the caller asks for more.
        assert_eq!(
            decrypt(&with_n("23"), PASS, 255, 1 << 20).map(|_| ()),
            Err(Error::WorkFactor)
        );
    }

    #[test]
    fn the_size_limit_is_checked_before_any_work() {
        let data = seal(&vec![0u8; 10_000]);
        assert_eq!(
            decrypt(&data, PASS, MAX_LOG_N, 9_999).map(|_| ()),
            Err(Error::TooBig)
        );
        assert_eq!(
            decrypt(&data, PASS, MAX_LOG_N, 10_000).unwrap().len(),
            10_000
        );
    }

    #[test]
    fn other_kinds_of_files_are_told_apart() {
        assert_eq!(parse_header(b"{}").unwrap_err(), Error::NotAge);
        assert_eq!(parse_header(b"").unwrap_err(), Error::NotAge);
        assert_eq!(
            parse_header(b"age-encryption.org/v2\n").unwrap_err(),
            Error::NotAge
        );
        let x25519 = b"age-encryption.org/v1\n-> X25519 abc\nAAAA\n--- AAAA\n";
        assert_eq!(parse_header(x25519).unwrap_err(), Error::Unsupported);
        let data = seal(b"x");
        let mut two = data.clone();
        // A second stanza (any) before the footer is not a passphrase file: the body line breaks.
        let at = parse_header(&data).unwrap().signed - 3;
        two.splice(
            at..at,
            b"-> scrypt AAAAAAAAAAAAAAAAAAAAAA 6\nAAAA\n"
                .iter()
                .copied(),
        );
        assert!(parse_header(&two).is_err());
        // Hostile headers: no end of line, huge line, bad base64, bad lengths, binary.
        for h in [
            &b"age-encryption.org/v1\n-> scrypt"[..],
            b"age-encryption.org/v1\n-> scrypt AAAAAAAAAAAAAAAAAAAAAA\n",
            b"age-encryption.org/v1\n-> scrypt AAAAAAAAAAAAAAAAAAAAAA 6 7\n",
            b"age-encryption.org/v1\n-> scrypt !!!!!!!!!!!!!!!!!!!!!! 6\nAAAA\n--- AAAA\n",
            b"age-encryption.org/v1\n-> scrypt AAAAAAAAAAAAAAAAAAAAAA 6\nAAAA\n--- AAAA\n",
            b"age-encryption.org/v1\n\xff\xfe\n",
        ] {
            assert!(parse_header(h).is_err(), "{h:?}");
        }
        let mut long = b"age-encryption.org/v1\n-> scrypt ".to_vec();
        long.extend(std::iter::repeat_n(b'A', 100_000));
        assert_eq!(parse_header(&long).unwrap_err(), Error::BadHeader);
        // Padding and non-canonical base64 are not accepted.
        assert!(
            parse_header(
                b"age-encryption.org/v1\n-> scrypt AAAAAAAAAAAAAAAAAAAAAB 6\nAAAA\n--- AAAA\n"
            )
            .is_err()
        );
    }

    #[test]
    fn passphrases_are_checked_for_a_new_file() {
        for weak in [
            "",
            "short",
            "12345678901",
            &"x".repeat(MAX_PASSPHRASE_BYTES + 1),
        ] {
            assert_eq!(
                encrypt_with(b"x", weak, FAST, &SALT, &KEY, &NONCE),
                Err(Error::WeakPassphrase),
                "{weak:?}"
            );
            assert_eq!(encrypt(b"x", weak), Err(Error::WeakPassphrase));
        }
        // Characters count, not bytes: twelve characters of three bytes each are enough.
        assert!(encrypt_with(b"x", &"ü".repeat(12), FAST, &SALT, &KEY, &NONCE).is_ok());
        assert_eq!(
            (
                strength(""),
                strength("abc"),
                strength("abcdefghijkl"),
                strength("Abcdefghij1!"),
                strength(&"a".repeat(20))
            ),
            (0, 1, 2, 3, 3)
        );
    }

    /// Runs `age` on a terminal (it only reads a passphrase from one); `None` when `age` or
    /// `python3` is not installed, so the test is skipped there.
    fn age_tool(passphrase: &str, args: &[&str]) -> Option<bool> {
        const DRIVER: &str = r"
import os, pty, sys, select, time
pw = sys.argv[1]; args = sys.argv[2:]
pid, fd = pty.fork()
if pid == 0:
    os.execvp(args[0], args)
sent = 0; buf = b''; end = time.time() + 120
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try: d = os.read(fd, 4096)
        except OSError: break
        if not d: break
        buf += d
        if buf.rstrip().endswith(b':') and sent < 2:
            os.write(fd, pw.encode() + b'\n'); sent += 1; buf = b''
_, st = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(st))
";
        let have = |tool: &str, arg: &str| {
            std::process::Command::new(tool)
                .arg(arg)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !have("age", "--version") || !have("python3", "--version") {
            eprintln!("age or python3 not installed: interop test skipped");
            return None;
        }
        let status = std::process::Command::new("python3")
            .args(["-I", "-c", DRIVER, passphrase])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        Some(status.status.success())
    }

    #[test]
    fn files_open_with_the_age_tool_and_the_age_tool_files_open_here() {
        let dir = tempfile::tempdir().unwrap();
        let (ours, theirs, plain_path, out_path) = (
            dir.path().join("ours.age"),
            dir.path().join("theirs.age"),
            dir.path().join("plain.bin"),
            dir.path().join("out.bin"),
        );
        let pass = "an interop passphrase 1";
        let plain: Vec<u8> = (0..150_000u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(&plain_path, &plain).unwrap();
        // Ours, opened by the tool.
        std::fs::write(&ours, encrypt(&plain, pass).unwrap()).unwrap();
        let Some(ok) = age_tool(
            pass,
            &[
                "age",
                "-d",
                "-o",
                out_path.to_str().unwrap(),
                ours.to_str().unwrap(),
            ],
        ) else {
            return;
        };
        assert!(ok, "the age tool did not open our file");
        assert_eq!(std::fs::read(&out_path).unwrap(), plain);
        // The tool's, opened here; also an empty file and one of exactly one chunk.
        for n in [0usize, 150_000] {
            std::fs::write(&plain_path, &plain[..n.min(plain.len())]).unwrap();
            let _ = std::fs::remove_file(&theirs);
            assert!(
                age_tool(
                    pass,
                    &[
                        "age",
                        "-p",
                        "-o",
                        theirs.to_str().unwrap(),
                        plain_path.to_str().unwrap()
                    ]
                )
                .unwrap()
            );
            let got = decrypt(&std::fs::read(&theirs).unwrap(), pass, MAX_LOG_N, 1 << 20).unwrap();
            assert_eq!(&got[..], &std::fs::read(&plain_path).unwrap()[..], "n {n}");
        }
        // The tool refuses a file with a flipped byte, as we do, and says nothing of the content.
        let mut bad = std::fs::read(&ours).unwrap();
        let last = bad.len() - 3;
        bad[last] ^= 1;
        std::fs::write(&ours, bad).unwrap();
        assert!(
            !age_tool(
                pass,
                &[
                    "age",
                    "-d",
                    "-o",
                    out_path.to_str().unwrap(),
                    ours.to_str().unwrap()
                ]
            )
            .unwrap()
        );
    }
}
