//! File names from the outside, made safe.
//!
//! A name that arrives with an attachment (from a message, a share, a
//! server's answer) or that a person typed is data, not a path. Every
//! backend and every interface runs it through [`sanitize_filename`] before
//! it names a file on disk, is shown as a title, or goes into a request.

/// The longest name [`sanitize_filename`] returns, in bytes of UTF-8. Most
/// file systems allow 255 bytes per name.
pub const MAX_FILENAME_BYTES: usize = 255;

/// What an empty or fully removed name becomes.
pub const FALLBACK_FILENAME: &str = "file";

/// The longest extension kept when a long name is shortened, in bytes
/// (with its dot).
const MAX_EXTENSION_BYTES: usize = 16;

/// Characters that never belong in a name: the separators and the
/// characters Windows reserves (`:` also opens an alternate data stream
/// there, and names a drive).
fn replaced(c: char) -> bool {
    matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
}

/// Invisible characters that change how a name reads or lays out, or that
/// carry nothing: format characters (bidirectional overrides and isolates,
/// zero-width characters, the byte order mark, soft hyphen, interlinear
/// annotation, tag characters) and the variation selectors that hide in a
/// name. They are dropped.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{034F}'
        | '\u{061C}'
        | '\u{115F}'..='\u{1160}'
        | '\u{17B4}'..='\u{17B5}'
        | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}'
        | '\u{3164}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}'
        | '\u{FFA0}'
        | '\u{FFF0}'..='\u{FFFB}'
        | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Whether `stem` (a name up to its first dot) is a device name Windows
/// reserves, with or without an extension: `CON`, `PRN`, `AUX`, `NUL`,
/// `CONIN$`, `CONOUT$`, `COM1`..`COM9`, `LPT1`..`LPT9` (also with the
/// superscript digits Windows accepts), in any case.
fn is_reserved_device(stem: &str) -> bool {
    let up = stem.trim_end_matches(' ').to_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(rest) = up.strip_prefix(prefix) {
            let mut it = rest.chars();
            if let (Some(d), None) = (it.next(), it.next())
                && matches!(d, '1'..='9' | '\u{00B9}' | '\u{00B2}' | '\u{00B3}')
            {
                return true;
            }
        }
    }
    false
}

/// Cuts `s` to at most `max` bytes on a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Dots and spaces at the ends of a name: Windows drops them, a leading dot
/// hides a file (and `.` and `..` are no names).
fn trim_ends(s: &str) -> &str {
    s.trim_matches(|c| c == '.' || c == ' ')
}

/// Shortens `name` to [`MAX_FILENAME_BYTES`], keeping a short extension.
fn shorten(name: &str) -> String {
    if name.len() <= MAX_FILENAME_BYTES {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= MAX_EXTENSION_BYTES => name.split_at(i),
        _ => (name, ""),
    };
    let stem = cut(stem, MAX_FILENAME_BYTES - ext.len());
    format!("{}{ext}", trim_ends(stem))
}

/// A safe single file name for `name`.
///
/// Total and never empty: whatever comes in, the result is a name of at
/// most [`MAX_FILENAME_BYTES`] bytes that
///
/// - has no path separator (`/`, `\`) and none of `< > : " | ? *`,
/// - has no control character (C0, DEL, C1, NUL, line and paragraph
///   separators) and no invisible format character (right-to-left
///   override, zero-width characters, byte order mark, tag characters),
/// - has no leading or trailing dot or space (so it is neither `.` nor `..`
///   nor hidden, and Windows keeps it as it is) and no run of spaces,
/// - does not start with `-` (a command line would read it as an option),
/// - is not a device name Windows reserves (`CON`, `NUL.txt`, `COM1`, ...),
///   which gets a leading `_`,
/// - keeps a short extension when a long name is cut,
/// - and is stable: `sanitize_filename(&sanitize_filename(x))` is the same
///   as `sanitize_filename(x)`.
///
/// The text of a name that is already safe is returned unchanged. A name
/// without anything usable becomes [`FALLBACK_FILENAME`].
#[must_use]
pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(MAX_FILENAME_BYTES + 8));
    let mut last_space = false;
    for c in name.chars() {
        let c = if invisible(c) || c == '\0' {
            continue;
        } else if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            // (Controls are dropped like invisible characters: a newline
            // in a name is never meant.)
            continue;
        } else if c.is_whitespace() {
            ' '
        } else if replaced(c) {
            '_'
        } else {
            c
        };
        if c == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(c);
    }
    let mut name = trim_ends(&out).to_string();
    if let Some(rest) = name.strip_prefix('-') {
        name = format!("_{rest}");
    }
    // (A name made only of dots and spaces is gone by now.)
    let mut name = if name.is_empty() {
        FALLBACK_FILENAME.to_string()
    } else {
        shorten(&name)
    };
    // The device check looks at the part before the first dot, after the
    // last cut, so a name cut down to one cannot slip through.
    let stem = name.split('.').next().unwrap_or_default();
    if is_reserved_device(stem) {
        name.insert(0, '_');
        name = shorten(&name);
    }
    if name.is_empty() {
        name = FALLBACK_FILENAME.to_string();
    }
    name
}

/// Whether `name` is exactly what [`sanitize_filename`] would return, so it
/// can be used as it is.
#[must_use]
pub fn is_safe_filename(name: &str) -> bool {
    sanitize_filename(name) == name
}

/// A name for a new file in a folder that already holds `taken` names: the
/// sanitised `name`, and ` (2)`, ` (3)`, ... before the extension while it
/// is taken (compared without regard to case). Never longer than
/// [`MAX_FILENAME_BYTES`].
#[must_use]
pub fn unique_filename(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = sanitize_filename(name);
    if !taken(&base.to_lowercase()) {
        return base;
    }
    let (stem, ext) = match base.rfind('.') {
        // (A "extension" longer than a real one is part of the stem; else the
        // suffix could not fit and the candidate would exceed the limit.)
        Some(i) if i > 0 && base.len() - i <= 16 => base.split_at(i),
        _ => (base.as_str(), ""),
    };
    for n in 2..10_000u32 {
        let suffix = format!(" ({n}){ext}");
        let stem = cut(stem, MAX_FILENAME_BYTES.saturating_sub(suffix.len()));
        let candidate = format!("{}{suffix}", stem.trim_end_matches(' '));
        if !taken(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    // (Ten thousand names taken: the last resort is a long number.)
    sanitize_filename(&format!("{}-{}", cut(&base, 200), u64::MAX))
}

#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    //! Entry for the fuzz target `filename_sanitize`: checks the promises of
    //! [`super::sanitize_filename`] and of the content check on arbitrary
    //! text and bytes. A broken promise is a panic, so a finding.
    use super::{MAX_FILENAME_BYTES, sanitize_filename, unique_filename};

    /// What `sanitize_filename` promises, checked on `name`.
    pub fn filename(name: &str) {
        let s = sanitize_filename(name);
        assert!(!s.is_empty() && s.len() <= MAX_FILENAME_BYTES, "length");
        assert!(!s.contains(['/', '\\', '\0']), "separator");
        assert!(!s.chars().any(char::is_control), "control");
        assert!(
            !s.starts_with(['.', ' ', '-']) && !s.ends_with(['.', ' ']),
            "ends"
        );
        assert!(!s.contains("  "), "space run");
        assert_eq!(sanitize_filename(&s), s, "not stable");
        let taken = |n: &str| n == s.to_lowercase();
        let u = unique_filename(name, taken);
        assert!(u.len() <= MAX_FILENAME_BYTES && !u.is_empty(), "unique");
        assert_eq!(sanitize_filename(&u), u, "unique is not safe");
    }

    /// The content check and the download guard on arbitrary bytes: total,
    /// bounded, and the chunks add up to what was pushed.
    pub fn bytes(data: &[u8]) {
        use crate::attachment::CHUNK_BYTES;
        use crate::content::{check_content, is_raster_image, sniff_mime};
        use crate::transfer::{DownloadGuard, Expect};
        let _ = sniff_mime(data);
        let _ = is_raster_image(data);
        let claim = std::str::from_utf8(&data[..data.len().min(16)]).unwrap_or("image/png");
        let _ = check_content(claim, data);
        let piece = usize::from(data.first().copied().unwrap_or(1)).max(1);
        for expect in [
            Expect::Anything,
            Expect::Bitmap,
            Expect::Claimed(claim.to_string()),
        ] {
            let limit = (data.len() as u64).saturating_sub(data.len() as u64 % 3);
            let Ok(mut g) = DownloadGuard::new(limit, None, expect) else {
                continue;
            };
            let mut out = 0usize;
            let mut failed = false;
            for p in data.chunks(piece) {
                match g.push(p) {
                    Ok(chunks) => {
                        for c in chunks {
                            assert!(c.data.len() <= CHUNK_BYTES);
                            assert_eq!(c.offset, out as u64);
                            out += c.data.len();
                        }
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            if !failed && let Ok(chunks) = g.finish() {
                for c in chunks {
                    out += c.data.len();
                }
                assert!(out <= data.len() && out as u64 <= limit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(input: &str, want: &str) {
        let got = sanitize_filename(input);
        assert_eq!(got, want, "input {input:?}");
        assert_eq!(sanitize_filename(&got), got, "not stable for {input:?}");
    }

    /// The properties every result has, whatever the input.
    fn assert_safe(input: &str) {
        let s = sanitize_filename(input);
        assert!(!s.is_empty(), "empty for {input:?}");
        assert!(s.len() <= MAX_FILENAME_BYTES, "long for {input:?}");
        assert!(
            !s.chars()
                .any(|c| c.is_control() || replaced(c) || invisible(c)),
            "{s:?} from {input:?}"
        );
        assert!(
            !s.starts_with(['.', ' ', '-']) && !s.ends_with(['.', ' ']),
            "{s:?}"
        );
        assert!(!s.contains("  "), "{s:?}");
        assert!(!is_reserved_device(s.split('.').next().unwrap()), "{s:?}");
        assert_eq!(sanitize_filename(&s), s, "not stable for {input:?}");
    }

    #[test]
    fn safe_names_stay_as_they_are() {
        for n in [
            "report.pdf",
            "a b.txt",
            "Ünïcödé Straße.docx",
            "日本語のファイル.png",
            "archive.tar.gz",
            "no_extension",
            "x",
            "a-b_c (1).txt",
            "emoji 🎉.png",
        ] {
            ok(n, n);
            assert!(is_safe_filename(n));
        }
    }

    #[test]
    fn path_separators_and_traversal_are_removed() {
        ok("../../etc/passwd", "_.._etc_passwd");
        ok("..\\..\\windows\\system32", "_.._windows_system32");
        ok("/etc/passwd", "_etc_passwd");
        ok("a/b/c.txt", "a_b_c.txt");
        ok("C:\\x\\y.txt", "C__x_y.txt");
        ok("..", "file");
        ok(".", "file");
        ok("...", "file");
        ok("./.", "_");
        ok("/", "_");
        ok("\\", "_");
        ok("..hidden", "hidden");
        ok(".bashrc", "bashrc");
    }

    #[test]
    fn control_and_invisible_characters_are_dropped() {
        ok("a\0b.txt", "ab.txt");
        ok("a\nb\r\tc.txt", "abc.txt");
        ok("a\u{7f}b", "ab");
        ok("a\u{85}b", "ab");
        ok("a\u{2028}b\u{2029}c", "abc");
        ok("a\u{200B}b\u{200D}c\u{FEFF}d", "abcd");
        ok("a\u{00AD}b", "ab");
        ok("\u{E0041}\u{E0042}x", "x");
        ok("\u{FE0F}x", "x");
    }

    #[test]
    fn the_right_to_left_override_cannot_turn_the_extension_around() {
        // "invoice" + RLO + "gpj.exe" shows as "invoiceexe.jpg" in a viewer
        // that honours the override.
        ok("invoice\u{202E}gpj.exe", "invoicegpj.exe");
        for c in ['\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}'] {
            ok(&format!("a{c}b"), "ab");
        }
        for c in [
            '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
        ] {
            ok(&format!("a{c}b"), "ab");
        }
    }

    #[test]
    fn reserved_windows_names_get_a_prefix() {
        for n in [
            "CON",
            "con",
            "Con.txt",
            "PRN",
            "AUX.tar.gz",
            "NUL",
            "nul.txt",
            "COM1",
            "com9.log",
            "LPT1",
            "lpt9.",
            "CONIN$",
            "CONOUT$",
            "COM\u{00B9}",
            "LPT\u{00B2}.txt",
            "CON .txt",
        ] {
            let s = sanitize_filename(n);
            assert!(s.starts_with('_'), "{n:?} -> {s:?}");
            assert_eq!(sanitize_filename(&s), s);
        }
        // Not reserved: other numbers, longer names.
        ok("COM0", "COM0");
        ok("COM10", "COM10");
        ok("CONSOLE.txt", "CONSOLE.txt");
        ok("LPT", "LPT");
        ok("a.CON", "a.CON");
    }

    #[test]
    fn windows_characters_and_the_ends_of_a_name() {
        ok("a<b>c:d\"e|f?g*h", "a_b_c_d_e_f_g_h");
        ok("name.", "name");
        ok("name. . ", "name");
        ok("  name  ", "name");
        ok("a    b", "a b");
        ok("a\u{00A0}\u{3000}b", "a b");
        ok("file.txt:stream", "file.txt_stream");
        ok("-rf", "_rf");
        ok("--option", "_-option");
        ok("", "file");
        ok("   ", "file");
        ok("\0\0", "file");
    }

    #[test]
    fn long_names_are_cut_and_keep_a_short_extension() {
        let long = format!("{}.pdf", "a".repeat(400));
        let s = sanitize_filename(&long);
        assert_eq!(s.len(), MAX_FILENAME_BYTES);
        assert!(s.ends_with("aaa.pdf"));
        // A long "extension" is not kept as one.
        let s = sanitize_filename(&format!("a.{}", "b".repeat(400)));
        assert_eq!(s.len(), MAX_FILENAME_BYTES);
        // Cut on a character boundary.
        let wide = "日".repeat(200);
        let s = sanitize_filename(&wide);
        assert!(s.len() <= MAX_FILENAME_BYTES && s.chars().all(|c| c == '日'));
        let s = sanitize_filename(&format!("{wide}.txt"));
        assert!(s.len() <= MAX_FILENAME_BYTES && s.rsplit('.').next() == Some("txt"));
        // A name that ends in dots after the cut loses them.
        let s = sanitize_filename(&format!("{}{}", "a".repeat(254), "...b"));
        assert!(!s.ends_with('.') && s.len() <= MAX_FILENAME_BYTES);
        // A reserved name cannot come out of a cut.
        assert_safe(&format!("CON{}", " ".repeat(300)));
        assert_safe(&format!("{}.{}", "x".repeat(300), "CON"));
    }

    #[test]
    fn unique_names_count_up_before_the_extension() {
        let taken = ["a.txt", "a (2).txt", "b"];
        let t = |n: &str| taken.contains(&n);
        assert_eq!(unique_filename("A.txt", t), "A (3).txt");
        assert_eq!(unique_filename("c.txt", t), "c.txt");
        assert_eq!(unique_filename("b", t), "b (2)");
        assert_eq!(unique_filename("../a.txt", t), "_a.txt");
        let always = |_: &str| true;
        let s = unique_filename("x.txt", always);
        assert!(s.len() <= MAX_FILENAME_BYTES && !s.is_empty());
        let long = format!("{}.txt", "z".repeat(300));
        let s = unique_filename(&long, |n| n == sanitize_filename(&long).to_lowercase());
        assert!(
            s.len() <= MAX_FILENAME_BYTES && s.ends_with(" (2).txt"),
            "{s}"
        );
    }

    /// Fuzz finding (crash-619a05a0): a long run after the last dot counted as
    /// the extension, so the " (2)" suffix pushed the name over the limit.
    #[test]
    fn unique_name_with_a_huge_dot_tail_stays_in_bounds() {
        let name = format!("%\u{7f}.{}", "\u{FFFD}".repeat(100));
        let s = sanitize_filename(&name);
        let u = unique_filename(&name, |n| n == s.to_lowercase());
        assert!(
            !u.is_empty() && u.len() <= MAX_FILENAME_BYTES,
            "{}",
            u.len()
        );
        assert_ne!(u, s);
        assert_eq!(sanitize_filename(&u), u);
    }

    /// A fixed set of nasty strings and all characters of a few classes:
    /// every result keeps the promises.
    #[test]
    fn every_result_keeps_the_promises() {
        let hostile = [
            "",
            ".",
            "..",
            "../",
            "..\\",
            "a\0",
            "\u{202E}",
            "CON",
            "nul.",
            "COM1.",
            " ",
            "a.  ",
            "-",
            "--",
            "\u{FEFF}",
            "💥",
            "%2e%2e%2f",
            "%00",
            "file\u{0}.php.jpg",
            "a\u{202E}b\u{202C}.txt",
            "Aux",
            "x/../../y",
            "~",
            "$HOME",
            "`id`",
            "$(id)",
            "a;b&c|d",
            "name\r\nSet-Cookie: x",
        ];
        for h in hostile {
            assert_safe(h);
        }
        // Every single character (up to the end of the BMP and a few more
        // planes' edges), alone and inside a name.
        let mut buf = String::new();
        for cp in (0..=0xFFFFu32).chain([0x10000, 0x1F600, 0xE0001, 0x10FFFF]) {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            buf.clear();
            buf.push(c);
            assert_safe(&buf);
            assert_safe(&format!("a{c}b.txt"));
            assert_safe(&format!("{c}{c}.{c}"));
        }
    }

    /// A small deterministic pseudo-random walk over a nasty alphabet.
    #[test]
    fn random_names_keep_the_promises() {
        let alphabet: Vec<char> =
            "ab.. //\\\\--::CON NUL COM1 LPT9\0\n\t\u{202E}\u{200B}\u{FEFF}日é💥*?<>|\"'~$%;"
                .chars()
                .collect();
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..20_000 {
            let mut s = String::new();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let len = (x % 40) as usize;
            for _ in 0..len {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                s.push(alphabet[(x % alphabet.len() as u64) as usize]);
            }
            assert_safe(&s);
        }
    }

    #[test]
    fn long_hostile_input_is_bounded() {
        let big = "../".repeat(100_000);
        let s = sanitize_filename(&big);
        assert!(s.len() <= MAX_FILENAME_BYTES);
        let s = sanitize_filename(&"\u{202E}".repeat(1_000_000));
        assert_eq!(s, "file");
    }
}
