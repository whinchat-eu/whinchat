//! Attachment metadata: what the bytes say a file is, compared with what the
//! sender claims, and a name that is safe to show and to store.

use whinchat_ipc::decoder::AttachmentCheck;
use whinchat_protocol::{AttachmentKind, MAX_ATTACHMENT_BYTES};

const MAX_NAME: usize = 128;

/// Extensions of programs, scripts and installers.
const EXECUTABLE_EXT: &[&str] = &[
    "exe", "com", "bat", "cmd", "msi", "scr", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "sh",
    "bash", "run", "appimage", "jar", "py", "pl", "rb", "app", "dll", "so", "desktop", "lnk",
    "reg", "hta", "cpl", "apk", "deb", "rpm", "pif", "gadget", "svg", "html", "htm", "xhtml",
];

struct Sniffed {
    mime: &'static str,
    /// A program or active content by its bytes.
    active: bool,
}

fn is(head: &[u8], at: usize, magic: &[u8]) -> bool {
    head.get(at..at + magic.len()) == Some(magic)
}

fn sniff(head: &[u8]) -> Sniffed {
    let m = |mime, active| Sniffed { mime, active };
    if is(head, 0, b"\x89PNG\r\n\x1a\n") {
        m("image/png", false)
    } else if is(head, 0, b"\xff\xd8\xff") {
        m("image/jpeg", false)
    } else if is(head, 0, b"GIF87a") || is(head, 0, b"GIF89a") {
        m("image/gif", false)
    } else if is(head, 0, b"RIFF") && is(head, 8, b"WEBP") {
        m("image/webp", false)
    } else if is(head, 0, b"RIFF") && is(head, 8, b"WAVE") {
        m("audio/wav", false)
    } else if is(head, 0, b"%PDF-") {
        m("application/pdf", false)
    } else if is(head, 0, b"PK\x03\x04") || is(head, 0, b"PK\x05\x06") {
        m("application/zip", false)
    } else if is(head, 0, b"\x1f\x8b") {
        m("application/gzip", false)
    } else if is(head, 0, b"7z\xbc\xaf\x27\x1c") {
        m("application/x-7z-compressed", false)
    } else if is(head, 0, b"Rar!\x1a\x07") {
        m("application/vnd.rar", false)
    } else if is(head, 4, b"ftyp") {
        if is(head, 8, b"M4A ") {
            m("audio/mp4", false)
        } else {
            m("video/mp4", false)
        }
    } else if is(head, 0, b"\x1a\x45\xdf\xa3") {
        m("video/webm", false)
    } else if is(head, 0, b"OggS") {
        m("audio/ogg", false)
    } else if is(head, 0, b"fLaC") {
        m("audio/flac", false)
    } else if is(head, 0, b"ID3") || (head.len() > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0) {
        m("audio/mpeg", false)
    } else if is(head, 0, b"\x7fELF") {
        m("application/x-executable", true)
    } else if is(head, 0, b"MZ") {
        m("application/vnd.microsoft.portable-executable", true)
    } else if is(head, 0, b"\xcf\xfa\xed\xfe") || is(head, 0, b"\xca\xfe\xba\xbe") {
        m("application/x-mach-binary", true)
    } else if is(head, 0, b"#!") {
        m("text/x-script", true)
    } else if looks_text(head) {
        let lower: Vec<u8> = head.iter().take(512).map(u8::to_ascii_lowercase).collect();
        let has = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
        if has(b"<svg") {
            m("image/svg+xml", true)
        } else if has(b"<!doctype html") || has(b"<html") || has(b"<script") {
            m("text/html", true)
        } else {
            m("text/plain", false)
        }
    } else {
        m("application/octet-stream", false)
    }
}

/// No NUL, mostly printable (UTF-8 text or ASCII).
fn looks_text(head: &[u8]) -> bool {
    if head.is_empty() || head.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    let odd = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        .count();
    odd * 20 <= text.chars().count()
}

fn normalise(mime: &str) -> String {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match m.as_str() {
        "image/jpg" | "image/pjpeg" => "image/jpeg".into(),
        "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "audio/wav".into(),
        "audio/x-m4a" => "audio/mp4".into(),
        "application/x-zip-compressed" => "application/zip".into(),
        "application/x-gzip" => "application/gzip".into(),
        "audio/mp3" => "audio/mpeg".into(),
        _ => m,
    }
}

fn agrees(sniffed: &str, claimed: &str) -> bool {
    if sniffed == claimed {
        return true;
    }
    match sniffed {
        // Any text type may be a plain-text file with a more precise name.
        "text/plain" => claimed.starts_with("text/") || claimed == "application/json",
        "application/zip" => {
            claimed.starts_with("application/vnd.openxmlformats-officedocument")
                || claimed.starts_with("application/vnd.oasis.opendocument")
                || matches!(
                    claimed,
                    "application/epub+zip"
                        | "application/java-archive"
                        | "application/vnd.android.package-archive"
                )
        }
        "video/mp4" => matches!(claimed, "video/quicktime" | "video/x-m4v" | "audio/mp4"),
        "audio/ogg" => matches!(claimed, "video/ogg" | "application/ogg" | "audio/opus"),
        "video/webm" => claimed == "audio/webm",
        _ => false,
    }
}

fn kind_of(mime: &str) -> AttachmentKind {
    if mime.starts_with("image/") {
        AttachmentKind::Image
    } else if mime.starts_with("video/") {
        AttachmentKind::Video
    } else if mime.starts_with("audio/") {
        AttachmentKind::Audio
    } else if mime == "application/pdf" || mime == "text/plain" {
        AttachmentKind::Document
    } else {
        AttachmentKind::Other
    }
}

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{061c}'
        )
}

/// The last path component, without control or direction characters, no
/// leading dots, at most [`MAX_NAME`] bytes with the extension kept.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !hidden(*c) && !matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let (stem, ext) = match cleaned.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, Some(e)),
        _ => (cleaned, None),
    };
    let ext_len = ext.map_or(0, |e| e.len() + 1);
    let mut stem: String = stem.to_string();
    while stem.len() + ext_len > MAX_NAME && stem.pop().is_some() {}
    let name = match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    };
    if name.is_empty() {
        "file".to_string()
    } else {
        name
    }
}

pub fn check(name: &str, claimed_mime: &str, head: &[u8], size: u64) -> AttachmentCheck {
    let sniffed = sniff(head);
    let safe = safe_name(name);
    let ext = safe.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let by_name = ext.as_deref().is_some_and(|e| EXECUTABLE_EXT.contains(&e));
    let claimed = normalise(claimed_mime);
    AttachmentCheck {
        sniffed_mime: sniffed.mime.to_string(),
        kind: kind_of(sniffed.mime),
        matches_claim: claimed == "application/octet-stream" && sniffed.mime == claimed
            || agrees(sniffed.mime, &claimed),
        executable: sniffed.active || by_name,
        safe_name: safe,
        size_ok: size <= MAX_ATTACHMENT_BYTES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_decide_what_a_file_is() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        let c = check("holiday.png", "image/png", png, 100);
        assert_eq!(
            (c.sniffed_mime.as_str(), c.kind),
            ("image/png", AttachmentKind::Image)
        );
        assert!(c.matches_claim && !c.executable && c.size_ok);
        // An executable that says it is a picture.
        let c = check("holiday.png", "image/png", b"MZ\x90\0\x03\0", 100);
        assert!(!c.matches_claim && c.executable);
        assert_eq!(c.kind, AttachmentKind::Other);
        let c = check("run.txt", "text/plain", b"\x7fELF\x02\x01", 10);
        assert!(!c.matches_claim && c.executable);
        let c = check("x.txt", "text/plain", b"#!/bin/sh\necho hi\n", 10);
        assert!(c.executable);
        // Active content: SVG and HTML are not pictures or text to open.
        let c = check(
            "logo.png",
            "image/png",
            b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>",
            10,
        );
        assert!(!c.matches_claim && c.executable);
        let c = check("a.txt", "text/plain", b"<!DOCTYPE html><html>", 10);
        assert!(c.executable);
        // Harmless refinements agree.
        assert!(check("n.md", "text/markdown", b"# title\nsome text\n", 10).matches_claim);
        assert!(
            check(
                "d.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                b"PK\x03\x04..",
                10
            )
            .matches_claim
        );
        assert!(check("p.jpg", "image/jpg", b"\xff\xd8\xff\xe0", 10).matches_claim);
        // Unknown bytes are not verified.
        let c = check("blob", "image/png", &[0, 1, 2, 3], 10);
        assert!(!c.matches_claim && c.sniffed_mime == "application/octet-stream");
        assert!(check("blob", "application/octet-stream", &[0, 1, 2, 3], 10).matches_claim);
        // By name too.
        assert!(check("setup.EXE", "application/octet-stream", &[0, 1], 10).executable);
        assert!(check("tool.AppImage", "", &[0, 1], 10).executable);
        assert!(!check("note.txt", "text/plain", b"hello", 10).executable);
    }

    #[test]
    fn size_cap() {
        assert!(check("a", "", b"x", MAX_ATTACHMENT_BYTES).size_ok);
        assert!(!check("a", "", b"x", MAX_ATTACHMENT_BYTES + 1).size_ok);
    }

    #[test]
    fn names_are_safe_to_show_and_store() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\Users\\x\\report.pdf"), "report.pdf");
        assert_eq!(safe_name("a\u{202e}fdp.exe"), "afdp.exe");
        assert_eq!(safe_name(".hidden"), "hidden");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("bad\0name\n.txt"), "badname.txt");
        let long = format!("{}.tar", "n".repeat(500));
        let s = safe_name(&long);
        assert!(s.len() <= MAX_NAME && s.ends_with(".tar"), "{s}");
        let wide = format!("{}.png", "é".repeat(200));
        let s = safe_name(&wide);
        assert!(s.len() <= MAX_NAME && s.ends_with(".png"));
    }
}
