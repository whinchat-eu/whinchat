//! The link preview of a page the *interface* fetched (`Request::ParsePreview`): the decoder
//! has no network, so the bytes come in the request. The strings come from the page head
//! (`preview::extract_with`), a relative picture address is resolved against the address of
//! the page and must then be an `https` address on a public-looking host, and the picture
//! (if given) is decoded under the image limits and re-encoded as a small PNG.
//!
//! Hostile pages: only the head is read, the first value of each tag wins (a flood of
//! `<meta>` tags costs time, not memory), strings are cut and cleaned, and `javascript:`,
//! `data:`, `file:`, `http:` and scheme-less picture addresses never leave the decoder.

use url::Url;
use whinchat_ipc::decoder::{
    MAX_PREVIEW_HTML_BYTES, MAX_PREVIEW_IMAGE_BYTES, MAX_PREVIEW_URL_BYTES, PREVIEW_PICTURE_SIDE,
    ParsedPreview, Refusal,
};

use crate::{image_ops, preview};

pub fn parse(html: &[u8], image: &[u8], base_url: &str) -> Result<ParsedPreview, Refusal> {
    if html.is_empty() && image.is_empty() {
        return Err(Refusal::BadRequest);
    }
    if html.len() > MAX_PREVIEW_HTML_BYTES || image.len() > MAX_PREVIEW_IMAGE_BYTES {
        return Err(Refusal::TooLarge);
    }
    let base = parse_base(base_url)?;
    let preview = if html.is_empty() {
        whinchat_ipc::decoder::LinkPreview::default()
    } else {
        preview::extract_with(html, |raw| resolve_picture(&base, raw))
    };
    let (image, image_error) = if image.is_empty() {
        (None, None)
    } else {
        match image_ops::decode(image, PREVIEW_PICTURE_SIDE) {
            Ok(i) => (Some(i), None),
            Err(e) => (None, Some(e)),
        }
    };
    Ok(ParsedPreview {
        preview,
        image,
        image_error,
    })
}

fn parse_base(base_url: &str) -> Result<Url, Refusal> {
    if base_url.len() > MAX_PREVIEW_URL_BYTES {
        return Err(Refusal::BadUrl);
    }
    let base = Url::parse(base_url).map_err(|_| Refusal::BadUrl)?;
    if base.scheme() != "https" || base.host_str().is_none_or(str::is_empty) {
        return Err(Refusal::BadUrl);
    }
    Ok(base)
}

/// The absolute address of a picture `raw` (as the page wrote it) against `base`, when it is an
/// acceptable one (see `preview::picture_url`).
fn resolve_picture(base: &Url, raw: &str) -> Option<String> {
    let raw = raw.trim();
    // The URL parser strips tabs and line breaks and reads a backslash as a slash; a value
    // that has any of them is not an address a page should have.
    if raw.is_empty()
        || raw.len() > MAX_PREVIEW_URL_BYTES
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let url = base.join(raw).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    preview::picture_url(url.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://news.example.invalid/a/b.html";

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let raw = vec![200u8; (w * h * 4) as usize];
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut out),
            &raw,
            w,
            h,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        out
    }

    #[test]
    fn strings_and_a_relative_picture_address() {
        let p = parse(
            br#"<head><title>T</title><meta property="og:image" content="/img/x.png">
            <meta property="og:title" content="Hello"></head>"#,
            b"",
            BASE,
        )
        .unwrap();
        assert_eq!(p.preview.title.as_deref(), Some("Hello"));
        assert_eq!(
            p.preview.image_url.as_deref(),
            Some("https://news.example.invalid/img/x.png")
        );
        assert!(p.image.is_none() && p.image_error.is_none());
        for (raw, want) in [
            (
                "//cdn.example.invalid/p.png",
                Some("https://cdn.example.invalid/p.png"),
            ),
            ("p.png", Some("https://news.example.invalid/a/p.png")),
            ("../p.png", Some("https://news.example.invalid/p.png")),
            ("http://cdn.example.invalid/p.png", None),
            ("javascript:alert(1)", None),
            ("JaVaScRiPt:alert(1)", None),
            ("data:image/png;base64,AAAA", None),
            ("file:///etc/passwd", None),
            ("blob:https://x.example.invalid/1", None),
            ("https://127.0.0.1/p.png", None),
            ("https://localhost/p.png", None),
            ("https://169.254.169.254/latest", None),
            ("/x\ny.png", None),
            ("\\\\host\\share\\x.png", None),
            ("ja\tvascript:alert(1)", None),
            ("", None),
        ] {
            let html = format!(r#"<meta property="og:image" content="{raw}">"#);
            let got = parse(html.as_bytes(), b"", BASE).unwrap().preview.image_url;
            assert_eq!(got.as_deref(), want, "{raw:?}");
        }
    }

    #[test]
    fn the_picture_is_decoded_small_or_reported() {
        let ok = parse(b"", &png(500, 300), BASE).unwrap();
        let img = ok.image.expect("decoded");
        assert!(img.width <= PREVIEW_PICTURE_SIDE && img.height <= PREVIEW_PICTURE_SIDE);
        assert_eq!((img.source_width, img.source_height), (500, 300));
        let bad = parse(b"<title>x</title>", b"not an image", BASE).unwrap();
        assert_eq!(bad.preview.title.as_deref(), Some("x"));
        assert!(bad.image.is_none());
        assert_eq!(bad.image_error, Some(Refusal::Unsupported));
        // A truncated PNG is malformed, not a crash.
        let mut cut = png(64, 64);
        cut.truncate(cut.len() / 2);
        assert!(parse(b"", &cut, BASE).unwrap().image_error.is_some());
    }

    #[test]
    fn bad_requests_are_refused_with_a_type() {
        assert_eq!(parse(b"", b"", BASE), Err(Refusal::BadRequest));
        for base in [
            "",
            "http://news.example.invalid/",
            "ftp://x.example.invalid/",
            "javascript:alert(1)",
            "not a url",
            "https://",
            "data:text/html,x",
        ] {
            assert_eq!(
                parse(b"<title>x</title>", b"", base),
                Err(Refusal::BadUrl),
                "{base:?}"
            );
        }
        assert_eq!(
            parse(
                b"<title>x</title>",
                b"",
                &format!("https://a.example.invalid/{}", "x".repeat(3000))
            ),
            Err(Refusal::BadUrl)
        );
        assert_eq!(
            parse(&vec![b'a'; MAX_PREVIEW_HTML_BYTES + 1], b"", BASE),
            Err(Refusal::TooLarge)
        );
        assert_eq!(
            parse(b"", &vec![0; MAX_PREVIEW_IMAGE_BYTES + 1], BASE),
            Err(Refusal::TooLarge)
        );
    }

    #[test]
    fn hostile_pages_stay_small_and_plain() {
        // A flood of meta tags, a huge title, deep nesting, invalid UTF-8, bidi controls.
        let mut flood = String::from("<head>");
        for i in 0..15_000 {
            flood.push_str(&format!(r#"<meta property="og:title{i}" content="x">"#));
        }
        flood.push_str(r#"<meta property="og:title" content="real"></head>"#);
        let p = parse(flood.as_bytes(), b"", BASE).unwrap();
        assert_eq!(p.preview.title.as_deref(), Some("real"));

        let deep = format!("{}<title>deep</title>", "<div>".repeat(150_000));
        let _ = parse(deep.as_bytes(), b"", BASE).unwrap();

        let big_title = format!("<title>{}</title>", "A".repeat(900_000));
        let p = parse(big_title.as_bytes(), b"", BASE).unwrap();
        assert!(p.preview.title.unwrap().chars().count() <= 200);

        let mut bad = b"<title>ok \xff\xfe\xc0\xaf ".to_vec();
        bad.extend("\u{202e}evil\u{200b}\u{0}</title>".as_bytes());
        let p = parse(&bad, b"", BASE).unwrap();
        let t = p.preview.title.unwrap();
        assert!(
            !t.chars().any(|c| c.is_control()
                || ('\u{202a}'..='\u{202e}').contains(&c)
                || c == '\u{200b}')
        );
    }
}
