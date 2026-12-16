//! What a file's first bytes say it is, against what its sender says.
//!
//! A media type that comes with a file (a header, a message's parameter, a
//! file name's ending) is a claim by the sender, and a sender can lie: an
//! HTML page called `image/png`, a program called `.jpg`. Nothing here
//! decodes a file; it reads a few magic bytes and compares families.
//! Whoever decodes the file stays responsible for its own checks.

/// How many leading bytes [`sniff_mime`] looks at; a caller that has
/// this many (or the whole file) gets the full answer.
pub const SNIFF_BYTES: usize = 512;

/// The media type the first bytes show, `None` for plain text and for
/// anything unknown. Only types that matter for a check are named: pictures,
/// documents, containers, audio and video, programs, scripts and HTML.
#[must_use]
pub fn sniff_mime(head: &[u8]) -> Option<&'static str> {
    let h = &head[..head.len().min(SNIFF_BYTES)];
    let starts = |p: &[u8]| h.starts_with(p);
    let at = |i: usize, p: &[u8]| h.len() >= i + p.len() && &h[i..i + p.len()] == p;
    if starts(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if starts(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return Some("image/gif");
    }
    if starts(b"RIFF") && at(8, b"WEBP") {
        return Some("image/webp");
    }
    if starts(b"RIFF") && at(8, b"WAVE") {
        return Some("audio/wav");
    }
    if starts(b"RIFF") && at(8, b"AVI ") {
        return Some("video/x-msvideo");
    }
    if starts(b"BM") && h.len() >= 14 && h[6..10] == [0, 0, 0, 0] {
        return Some("image/bmp");
    }
    if starts(b"II*\0") || starts(b"MM\0*") {
        return Some("image/tiff");
    }
    if starts(b"\0\0\x01\0") {
        return Some("image/x-icon");
    }
    if at(4, b"ftyp") {
        return Some(match h.get(8..12) {
            Some(b"avif" | b"avis") => "image/avif",
            Some(b"heic" | b"heix" | b"mif1" | b"msf1") => "image/heic",
            Some(b"qt  ") => "video/quicktime",
            _ => "video/mp4",
        });
    }
    if starts(b"\x1a\x45\xdf\xa3") {
        return Some("video/webm");
    }
    if starts(b"OggS") {
        return Some("audio/ogg");
    }
    if starts(b"fLaC") {
        return Some("audio/flac");
    }
    if starts(b"ID3") || (h.len() >= 2 && h[0] == 0xff && h[1] & 0xe0 == 0xe0 && h[1] & 0x06 != 0) {
        return Some("audio/mpeg");
    }
    if starts(b"%PDF-") {
        return Some("application/pdf");
    }
    if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") {
        return Some("application/zip");
    }
    if starts(b"\x1f\x8b") {
        return Some("application/gzip");
    }
    if starts(b"7z\xbc\xaf\x27\x1c") {
        return Some("application/x-7z-compressed");
    }
    if starts(b"Rar!\x1a\x07") {
        return Some("application/vnd.rar");
    }
    if starts(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Some("application/x-ole-storage");
    }
    if starts(b"MZ") {
        return Some("application/x-msdownload");
    }
    if starts(b"\x7fELF") {
        return Some("application/x-executable");
    }
    if starts(b"\xfe\xed\xfa\xce")
        || starts(b"\xfe\xed\xfa\xcf")
        || starts(b"\xce\xfa\xed\xfe")
        || starts(b"\xcf\xfa\xed\xfe")
        || starts(b"\xca\xfe\xba\xbe")
    {
        return Some("application/x-mach-binary");
    }
    if starts(b"#!") {
        return Some("text/x-script");
    }
    // Text formats: look past a byte order mark and leading blanks.
    let text = h.strip_prefix(b"\xef\xbb\xbf").unwrap_or(h);
    let text = text.trim_ascii_start();
    let lower: Vec<u8> = text.iter().take(64).map(u8::to_ascii_lowercase).collect();
    let l = |p: &[u8]| lower.starts_with(p);
    if l(b"<!doctype html")
        || l(b"<html")
        || l(b"<head")
        || l(b"<body")
        || l(b"<script")
        || l(b"<iframe")
    {
        return Some("text/html");
    }
    if l(b"<svg")
        || ((l(b"<?xml") || l(b"<!--") || l(b"<!doctype svg"))
            && contains(&text.to_ascii_lowercase(), b"<svg"))
    {
        return Some("image/svg+xml");
    }
    None
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The type without parameters, in lower case (`Image/PNG; x=y` is
/// `image/png`).
#[must_use]
pub fn essence(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// Whether a media type says nothing about the content (empty,
/// `application/octet-stream` and the like): such a claim is no claim, and a
/// caller may take the type from the file name's ending instead.
#[must_use]
pub fn is_generic_type(mime: &str) -> bool {
    generic(&essence(mime))
}

/// A claim that says nothing about the content.
fn generic(claimed: &str) -> bool {
    matches!(
        claimed,
        "" | "application/octet-stream"
            | "binary/octet-stream"
            | "application/x-download"
            | "application/force-download"
            | "application/unknown"
            | "*/*"
    )
}

/// What a comparison of a claimed type with the content found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentCheck {
    /// The content fits the claim.
    Match,
    /// The claim says nothing (no type, or a generic one), or the content
    /// is text or unknown and the claim is not a binary format.
    Unknown,
    /// The content is something else than claimed.
    Mismatch,
}

/// The family of a type: types of one family are one thing for the check
/// (`image/jpg` is `image/jpeg`; every OOXML or ODF document is a ZIP).
fn family(mime: &str) -> &str {
    match mime {
        "image/jpg" | "image/pjpeg" => "image/jpeg",
        "image/x-png" => "image/png",
        "image/vnd.microsoft.icon" | "image/ico" => "image/x-icon",
        "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "audio/wav",
        "audio/mp3" | "audio/x-mpeg" => "audio/mpeg",
        "video/x-m4v"
        | "audio/mp4"
        | "audio/x-m4a"
        | "video/3gpp"
        | "video/3gpp2"
        | "video/x-matroska-mp4" => "video/mp4",
        "video/x-matroska" | "audio/webm" | "audio/x-matroska" => "video/webm",
        "application/x-zip-compressed"
        | "application/java-archive"
        | "application/epub+zip"
        | "application/vnd.android.package-archive" => "application/zip",
        "application/x-gzip" | "application/x-tar-gz" => "application/gzip",
        "application/x-rar-compressed" | "application/x-rar" => "application/vnd.rar",
        "application/vnd.ms-excel"
        | "application/msword"
        | "application/vnd.ms-powerpoint"
        | "application/vnd.ms-outlook" => "application/x-ole-storage",
        "application/x-dosexec"
        | "application/vnd.microsoft.portable-executable"
        | "application/x-msdos-program" => "application/x-msdownload",
        "application/x-elf" | "application/x-sharedlib" | "application/x-pie-executable" => {
            "application/x-executable"
        }
        "application/xhtml+xml" => "text/html",
        m if m.starts_with("application/vnd.openxmlformats-officedocument.")
            || m.starts_with("application/vnd.oasis.opendocument.") =>
        {
            "application/zip"
        }
        m => m,
    }
}

/// Whether a sniffed type is something that runs or renders active content;
/// a file like that under a harmless claim is the classic spoof.
fn active(sniffed: &str) -> bool {
    matches!(
        sniffed,
        "application/x-msdownload"
            | "application/x-executable"
            | "application/x-mach-binary"
            | "text/x-script"
            | "text/html"
            | "image/svg+xml"
    )
}

/// Compares what the sender claims (`claimed`, a media type, may be empty)
/// with what the first bytes of the file show.
///
/// - A generic or missing claim is [`ContentCheck::Unknown`].
/// - Content that is a known binary type must belong to the claimed
///   family, else [`ContentCheck::Mismatch`].
/// - Active content (a program, a script, HTML, SVG) under a claim of
///   another family is a mismatch.
/// - A claim of a binary type the content does not show (a "PNG" that is
///   text or noise) is a mismatch, for the types whose magic bytes are
///   known (pictures, PDF, ZIP, audio and video).
/// - Text claims (`text/*`, JSON, XML) with content that is not a known
///   binary type or active content are a match.
#[must_use]
pub fn check_content(claimed: &str, head: &[u8]) -> ContentCheck {
    let claimed = essence(claimed);
    if generic(&claimed) {
        return ContentCheck::Unknown;
    }
    let claim = family(&claimed);
    let sniffed = sniff_mime(head);
    match sniffed {
        Some(s) => {
            let s = family(s);
            if s == claim
                // A text/plain or text/* claim for a script is what a script is.
                || (s == "text/x-script" && claim.starts_with("text/"))
                // An XML claim for an SVG; SVG as `application/xml`.
                || (s == "image/svg+xml" && matches!(claim, "application/xml" | "text/xml"))
            {
                ContentCheck::Match
            } else if active(s) || binary_known(s) || binary_known(claim) {
                ContentCheck::Mismatch
            } else {
                ContentCheck::Unknown
            }
        }
        None => {
            if binary_known(claim) && !head.is_empty() {
                // Too little to tell (a head cut short) is no proof.
                if head.len() >= 16 {
                    ContentCheck::Mismatch
                } else {
                    ContentCheck::Unknown
                }
            } else if head.is_empty() {
                ContentCheck::Unknown
            } else {
                ContentCheck::Match
            }
        }
    }
}

/// Types whose magic bytes the sniffer knows, so that a claim of one of
/// them can be held against content that shows none of them.
fn binary_known(family: &str) -> bool {
    matches!(
        family,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/tiff"
            | "image/x-icon"
            | "image/avif"
            | "image/heic"
            | "audio/wav"
            | "audio/mpeg"
            | "audio/ogg"
            | "audio/flac"
            | "video/mp4"
            | "video/webm"
            | "video/quicktime"
            | "video/x-msvideo"
            | "application/pdf"
            | "application/zip"
            | "application/gzip"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
            | "application/x-ole-storage"
            | "application/x-msdownload"
            | "application/x-executable"
            | "application/x-mach-binary"
    )
}

/// Whether the first bytes are a raster picture a thumbnail may be: PNG,
/// JPEG, GIF, WebP, BMP, TIFF, ICO, AVIF or HEIC. SVG is not (it is a
/// document that can run scripts); a decoder gets bitmaps only.
#[must_use]
pub fn is_raster_image(head: &[u8]) -> bool {
    matches!(
        sniff_mime(head),
        Some(
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "image/bmp"
                | "image/tiff"
                | "image/x-icon"
                | "image/avif"
                | "image/heic"
        )
    )
}

/// The kind of file for the icon, from a media type (the claim) or, when
/// that says nothing, from the name's ending.
#[must_use]
pub fn kind_of(mime: &str, name: &str) -> crate::AttachmentKind {
    use crate::AttachmentKind::{Audio, Document, Image, Other, Video};
    let m = essence(mime);
    let by_mime = if m.starts_with("image/") {
        Image
    } else if m.starts_with("video/") {
        Video
    } else if m.starts_with("audio/") {
        Audio
    } else if m == "application/pdf"
        || m.starts_with("text/")
        || m.contains("document")
        || m.contains("sheet")
        || m.contains("presentation")
        || m == "application/msword"
        || m.starts_with("application/vnd.ms-")
    {
        Document
    } else {
        Other
    };
    if by_mime != Other {
        return by_mime;
    }
    match extension(name).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif"
        | "heic" | "svg" => Image,
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "3gp" => Video,
        "mp3" | "m4a" | "wav" | "ogg" | "oga" | "opus" | "flac" | "aac" => Audio,
        "pdf" | "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt"
        | "pptx" | "odp" | "csv" | "json" | "xml" | "html" | "htm" => Document,
        _ => Other,
    }
}

/// The claimed media type of a file name's ending, empty when the ending is
/// not one of the common ones. A claim by name is as weak as any other.
#[must_use]
pub fn mime_of_name(name: &str) -> &'static str {
    match extension(name).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "txt" | "md" | "csv" | "log" => "text/plain",
        "json" => "application/json",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "",
    }
}

/// The ending of a name in lower case, without the dot; empty when there is
/// none.
fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 8 => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AttachmentKind;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
    const HTML: &[u8] = b"  <!DOCTYPE html><html><script>alert(1)</script>";
    const EXE: &[u8] = b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0";

    #[test]
    fn magic_bytes_name_the_common_types() {
        for (head, want) in [
            (PNG, "image/png"),
            (JPEG, "image/jpeg"),
            (b"GIF89a\x01\0\x01\0" as &[u8], "image/gif"),
            (b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
            (b"RIFF\x24\0\0\0WAVEfmt ", "audio/wav"),
            (b"%PDF-1.7\n", "application/pdf"),
            (b"PK\x03\x04\x14\0", "application/zip"),
            (b"\0\0\0\x18ftypmp42\0\0\0\0", "video/mp4"),
            (b"\0\0\0\x18ftypheic\0\0\0\0", "image/heic"),
            (b"\0\0\0\x1cftypavif\0\0\0\0", "image/avif"),
            (b"ID3\x04\0\0", "audio/mpeg"),
            (b"\xff\xfb\x90\0", "audio/mpeg"),
            (b"OggS\0\x02", "audio/ogg"),
            (EXE, "application/x-msdownload"),
            (b"\x7fELF\x02\x01\x01", "application/x-executable"),
            (b"#!/bin/sh\necho", "text/x-script"),
            (HTML, "text/html"),
            (
                b"<svg xmlns='http://www.w3.org/2000/svg'/>",
                "image/svg+xml",
            ),
            (b"<?xml version='1.0'?><svg/>", "image/svg+xml"),
            (b"\xef\xbb\xbf<html>", "text/html"),
        ] {
            assert_eq!(
                sniff_mime(head),
                Some(want),
                "{:?}",
                &head[..head.len().min(12)]
            );
        }
        for none in [
            &b""[..],
            b"hello world",
            b"{\"a\":1}",
            b"\0\0\0\0",
            b"<p>plain</p>",
            b"<?xml version='1.0'?><note/>",
        ] {
            assert_eq!(sniff_mime(none), None, "{none:?}");
        }
    }

    #[test]
    fn a_claim_is_held_against_the_content() {
        use ContentCheck::{Match, Mismatch, Unknown};
        // The claim fits.
        assert_eq!(check_content("image/png", PNG), Match);
        assert_eq!(check_content("Image/PNG; charset=binary", PNG), Match);
        assert_eq!(check_content("image/jpg", JPEG), Match);
        assert_eq!(
            check_content(
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                b"PK\x03\x04rest of a zip"
            ),
            Match
        );
        assert_eq!(check_content("text/plain", b"just words"), Match);
        assert_eq!(check_content("application/json", b"{\"a\":1}"), Match);
        assert_eq!(check_content("text/html", HTML), Match);
        // The claim says nothing.
        for generic in ["", "application/octet-stream", "binary/octet-stream"] {
            assert_eq!(check_content(generic, HTML), Unknown);
            assert_eq!(check_content(generic, EXE), Unknown);
        }
        // Spoofs.
        assert_eq!(check_content("image/png", HTML), Mismatch);
        assert_eq!(check_content("image/png", EXE), Mismatch);
        assert_eq!(check_content("image/png", JPEG), Mismatch);
        assert_eq!(check_content("text/plain", EXE), Mismatch);
        assert_eq!(check_content("text/plain", HTML), Mismatch);
        assert_eq!(check_content("application/pdf", PNG), Mismatch);
        assert_eq!(
            check_content("image/jpeg", b"this is not a picture at all, only words"),
            Mismatch
        );
        assert_eq!(check_content("application/pdf", b"MZ\0\0"), Mismatch);
        // A head cut short proves nothing.
        assert_eq!(check_content("image/png", b"ab"), Unknown);
        assert_eq!(check_content("image/png", b""), Unknown);
        // A script under text/* is a script, as claimed.
        assert_eq!(check_content("text/plain", b"#!/bin/sh\n"), Match);
        assert_eq!(check_content("application/xml", b"<svg/>"), Match);
        assert_eq!(check_content("image/svg+xml", b"<svg/>"), Match);
        assert_eq!(check_content("image/png", b"<svg/>"), Mismatch);
        // Unknown binary content under an unknown type is not judged.
        assert_eq!(
            check_content("application/x-custom", b"\0\x01\x02 binary"),
            Match
        );
    }

    #[test]
    fn only_bitmaps_are_thumbnails() {
        assert!(is_raster_image(PNG) && is_raster_image(JPEG));
        assert!(is_raster_image(b"GIF89a\x01\0\x01\0"));
        assert!(!is_raster_image(b"<svg/>"));
        assert!(!is_raster_image(HTML) && !is_raster_image(EXE) && !is_raster_image(b""));
        assert!(!is_raster_image(b"%PDF-1.4"));
    }

    #[test]
    fn kinds_come_from_the_claim_then_the_name() {
        assert_eq!(kind_of("image/png", "x"), AttachmentKind::Image);
        assert_eq!(kind_of("video/mp4", "x"), AttachmentKind::Video);
        assert_eq!(kind_of("audio/ogg", "x"), AttachmentKind::Audio);
        assert_eq!(kind_of("application/pdf", "x"), AttachmentKind::Document);
        assert_eq!(kind_of("text/plain", "x"), AttachmentKind::Document);
        assert_eq!(kind_of("", "photo.JPG"), AttachmentKind::Image);
        assert_eq!(
            kind_of("application/octet-stream", "clip.mkv"),
            AttachmentKind::Video
        );
        assert_eq!(kind_of("", "tool.exe"), AttachmentKind::Other);
        assert_eq!(kind_of("", ".png"), AttachmentKind::Other);
        assert_eq!(mime_of_name("a.PNG"), "image/png");
        assert_eq!(mime_of_name("a.unknownext"), "");
        assert_eq!(mime_of_name("noext"), "");
    }

    /// The sniffer and the check are total on any bytes and any claim.
    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut x: u64 = 0x1234_5678_9ABC_DEF0;
        let claims = [
            "",
            "image/png",
            "text/plain",
            "application/pdf",
            "x/y;z",
            "\u{202E}",
        ];
        for _ in 0..5_000 {
            let mut buf = Vec::new();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            for _ in 0..(x % 700) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                buf.push(x as u8);
            }
            let _ = sniff_mime(&buf);
            for c in claims {
                let _ = check_content(c, &buf);
            }
            let _ = is_raster_image(&buf);
        }
    }
}
