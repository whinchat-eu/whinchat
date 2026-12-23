//! The real `whinchat-decoder` process behind the `Decoder` handle: every
//! format, hostile input, crash and timeout handling, and the sandbox state.

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageFormat as F, RgbaImage};
use whinchat_ipc::decoder::{
    DecodeError, Decoder, ImageFormat, MAX_RESPONSE_BYTES, MAX_THUMBNAIL_SIDE, Refusal, Response,
    ResponseFrame, encode,
};
use whinchat_protocol::AttachmentKind;
use whinchat_sandbox::SeccompState;

const EXE: &str = env!("CARGO_BIN_EXE_whinchat-decoder");

fn sandbox_possible() -> bool {
    let ok = whinchat_sandbox::landlock_abi() >= 1 && whinchat_sandbox::seccomp_available();
    if !ok {
        eprintln!("NOTE: no Landlock or seccomp here: the decoder tests run WITHOUT the sandbox");
        assert!(
            std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
            "WHINCHAT_REQUIRE_SANDBOX is set, but the sandbox is not available"
        );
    }
    ok
}

fn decoder() -> Decoder {
    let d = Decoder::new(EXE);
    // BENCH_NO_SANDBOX (with the feature `whinchat-sandbox/developer` in a
    // release build) measures without the sandbox.
    if sandbox_possible() && std::env::var_os("BENCH_NO_SANDBOX").is_none() {
        d
    } else {
        d.with_env("WHINCHAT_SANDBOX", "off")
    }
}

/// A synthetic picture: a gradient with a hard edge.
fn picture(w: u32, h: u32) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([
            (x * 255 / w) as u8,
            (y * 255 / h) as u8,
            ((x ^ y) & 255) as u8,
            255,
        ])
    }))
}

fn encoded(img: &DynamicImage, f: F) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    // JPEG has no alpha channel.
    let img = if f == F::Jpeg {
        DynamicImage::ImageRgb8(img.to_rgb8())
    } else {
        img.clone()
    };
    img.write_to(&mut out, f).unwrap();
    out.into_inner()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in data {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A PNG that claims `w` x `h` pixels and carries no pixel data.
fn png_bomb(w: u32, h: u32) -> Vec<u8> {
    png_claiming(w, h, 8, 6)
}

/// The same with a bit depth and a colour type of its own.
fn png_claiming(w: u32, h: u32, depth: u8, color: u8) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color, 0, 0, 0]);
    let chunk = |kind: &[u8; 4], data: &[u8], out: &mut Vec<u8>| {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    };
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(b"IHDR", &ihdr, &mut png);
    // A zlib stream of nothing, then the end.
    chunk(b"IDAT", &[0x78, 0x9c, 0x03, 0, 0, 0, 0, 1], &mut png);
    chunk(b"IEND", &[], &mut png);
    png
}

#[tokio::test]
async fn every_format_comes_back_as_a_small_png() {
    let d = decoder();
    let img = picture(400, 200);
    for (f, want) in [
        (F::Png, ImageFormat::Png),
        (F::Jpeg, ImageFormat::Jpeg),
        (F::Gif, ImageFormat::Gif),
        (F::WebP, ImageFormat::WebP),
    ] {
        let out = d
            .decode_image(&encoded(&img, f), 100)
            .await
            .unwrap_or_else(|e| panic!("{f:?}: {e}"));
        assert_eq!(out.format, want);
        assert_eq!((out.source_width, out.source_height), (400, 200), "{f:?}");
        assert_eq!(
            (out.width, out.height),
            (100, 50),
            "{f:?}: aspect ratio kept"
        );
        // What came back is a plain PNG of that size.
        let back = image::load_from_memory_with_format(&out.png, F::Png).unwrap();
        assert_eq!((back.width(), back.height()), (100, 50));
        assert_eq!(&out.png[..8], b"\x89PNG\r\n\x1a\n");
    }
    // A picture that fits is not enlarged.
    let small = d
        .decode_image(&encoded(&picture(30, 20), F::Png), 512)
        .await
        .unwrap();
    assert_eq!((small.width, small.height), (30, 20));
    // A tall one is limited by its height.
    let tall = d
        .decode_image(&encoded(&picture(50, 400), F::Png), 100)
        .await
        .unwrap();
    assert_eq!((tall.width, tall.height), (13, 100));
}

#[tokio::test]
async fn what_is_not_a_supported_image_is_refused_and_the_decoder_lives_on() {
    let d = decoder();
    for junk in [
        &b""[..],
        b"hello, this is text",
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>1</script></svg>",
        b"BM\0\0\0\0\0\0\0\0\0\0\0\0",
        b"\x89PNG\r\n\x1a\n",
        &[0xff; 64],
    ] {
        let e = d.decode_image(junk, 64).await.unwrap_err();
        assert!(
            matches!(
                e,
                DecodeError::Refused(Refusal::Unsupported | Refusal::Malformed)
            ),
            "{e:?}"
        );
    }
    // A cut-off picture and one with flipped bytes.
    let png = encoded(&picture(64, 64), F::Png);
    assert!(matches!(
        d.decode_image(&png[..png.len() / 2], 64).await,
        Err(DecodeError::Refused(Refusal::Malformed))
    ));
    let mut bad = encoded(&picture(64, 64), F::Jpeg);
    for i in (200..bad.len()).step_by(7) {
        bad[i] ^= 0x5a;
    }
    // Decodes to something or is refused; it never takes the decoder down.
    let _ = d.decode_image(&bad, 64).await;
    assert!(d.decode_image(&png, 64).await.is_ok());
}

#[tokio::test]
async fn a_decompression_bomb_is_refused_before_a_pixel_is_made() {
    let d = decoder();
    let t = Instant::now();
    for (w, h) in [
        (40_000, 40_000),
        (100_000, 1),
        (16_385, 16_385),
        (9000, 9000),
    ] {
        let e = d.decode_image(&png_bomb(w, h), 64).await.unwrap_err();
        assert_eq!(e, DecodeError::Refused(Refusal::TooLarge), "{w}x{h}");
    }
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(
        d.decode_image(&encoded(&picture(8, 8), F::Png), 8)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn bad_arguments_never_reach_the_process() {
    let d = decoder();
    assert_eq!(
        d.decode_image(b"x", 0).await.unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.decode_image(b"x", MAX_THUMBNAIL_SIDE + 1)
            .await
            .unwrap_err(),
        DecodeError::BadArgument
    );
    assert!(d.sandbox_report().await.is_none(), "no process was started");
}

#[tokio::test]
async fn link_previews_and_attachment_checks() {
    let d = decoder();
    let p = d
        .link_preview(
            br#"<head><title>T</title><meta property="og:description" content="D">
            <meta property="og:image" content="https://i.example.invalid/x.png"></head>"#,
        )
        .await
        .unwrap();
    assert_eq!(p.title.as_deref(), Some("T"));
    assert_eq!(p.description.as_deref(), Some("D"));
    assert_eq!(
        p.image_url.as_deref(),
        Some("https://i.example.invalid/x.png")
    );
    let a = d
        .check_attachment("../../x/holiday.png", "image/png", b"MZ\x90\0", 5)
        .await
        .unwrap();
    assert_eq!(a.safe_name, "holiday.png");
    assert!(!a.matches_claim && a.executable && a.kind == AttachmentKind::Other);
}

#[tokio::test]
async fn the_decoder_runs_in_its_sandbox() {
    if !sandbox_possible() {
        return;
    }
    let d = decoder();
    d.decode_image(&encoded(&picture(8, 8), F::Png), 8)
        .await
        .unwrap();
    let r = d.sandbox_report().await.unwrap();
    assert_eq!(r.profile, "decoder");
    assert!(r.fs_rules && r.hardened && !r.developer_override, "{r:?}");
    assert_eq!(r.seccomp, SeccompState::Kill, "{r:?}");
    assert!(r.net_ports.is_empty(), "no TCP port at all: {r:?}");
    if r.landlock_abi >= 4 {
        assert!(r.net_rules, "{r:?}");
    }
    let pid = d.process_id().await.unwrap();
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    for want in ["NoNewPrivs:\t1", "Seccomp:\t2"] {
        assert!(status.contains(want), "{want} in\n{status}");
    }
}

#[tokio::test]
async fn a_killed_decoder_is_started_again() {
    let d = decoder();
    let png = encoded(&picture(16, 16), F::Png);
    d.decode_image(&png, 16).await.unwrap();
    let pid = d.process_id().await.unwrap();
    // SAFETY: SIGKILL to the decoder's own process id, which this test started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    // The call that finds it dead fails; the next one starts a new process.
    let mut crashed = false;
    for _ in 0..20 {
        match d.decode_image(&png, 16).await {
            Err(DecodeError::Crashed) => crashed = true,
            Ok(_) => break,
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(crashed);
    assert!(d.decode_image(&png, 16).await.is_ok());
    assert_ne!(d.process_id().await.unwrap(), pid);
}

#[tokio::test]
async fn parallel_calls_are_served_one_after_the_other() {
    let d = std::sync::Arc::new(decoder());
    let png = std::sync::Arc::new(encoded(&picture(200, 100), F::Png));
    let mut tasks = Vec::new();
    for i in 0..12u32 {
        let (d, png) = (d.clone(), png.clone());
        tasks.push(tokio::spawn(async move {
            d.decode_image(&png, 20 + i).await.unwrap()
        }));
    }
    for (i, t) in tasks.into_iter().enumerate() {
        assert_eq!(t.await.unwrap().width, 20 + i as u32);
    }
}

// --- a pretend decoder: timeouts, crashes and lies ------------------------

/// A shell script that plays a decoder: it says `Ready` and then does
/// `body`. The sandbox is not involved; this tests the handle's handling of a
/// process that misbehaves.
fn fake(name: &str, body: &str) -> (PathBuf, Decoder) {
    let dir = fake_dir(name);
    let ready = encode(
        &ResponseFrame {
            id: 0,
            response: Response::Ready(whinchat_sandbox::SandboxReport::default()),
        },
        MAX_RESPONSE_BYTES,
    )
    .unwrap();
    std::fs::write(dir.join("ready.bin"), ready).unwrap();
    let script = dir.join("decoder.sh");
    write_script(
        &script,
        &format!("#!/bin/sh\ncat '{}/ready.bin'\n{body}\n", dir.display()),
    );
    let d = Decoder::new(&script).with_timeout(Duration::from_millis(700));
    (dir, d)
}

fn fake_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("fake-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes an executable script from a child process. A write descriptor of this process, even
/// one held for an instant, is inherited by every child another test thread forks meanwhile, and
/// running the script then fails with ETXTBSY ("Text file busy"): `Unavailable` (seen on CI).
fn write_script(path: &Path, body: &str) {
    let mut sh = std::process::Command::new("sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success(), "writes {}", path.display());
}

#[tokio::test]
async fn a_silent_decoder_is_killed_after_the_time_limit() {
    let (dir, d) = fake("hang", "exec sleep 30");
    let png = encoded(&picture(8, 8), F::Png);
    let t = Instant::now();
    assert_eq!(
        d.decode_image(&png, 8).await.unwrap_err(),
        DecodeError::Timeout
    );
    assert!(t.elapsed() < Duration::from_secs(3));
    assert!(d.process_id().await.is_none(), "the process is gone");
    // The next request starts a new process (which hangs again).
    assert_eq!(
        d.decode_image(&png, 8).await.unwrap_err(),
        DecodeError::Timeout
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_decoder_that_dies_or_lies_is_a_crash() {
    let png = encoded(&picture(8, 8), F::Png);
    for (name, body) in [
        ("exits", "exit 1"),
        // A frame length far above the limit, then silence.
        ("hugelen", "printf '\\377\\377\\377\\377'; exec sleep 30"),
        ("zerolen", "printf '\\000\\000\\000\\000'; exec sleep 30"),
        // A frame of the right size with junk inside.
        (
            "junk",
            "printf '\\000\\000\\000\\004\\377\\377\\377\\377'; exec sleep 30",
        ),
    ] {
        let (dir, d) = fake(name, body);
        // Each of these ends at once, so a long limit costs nothing; a short one
        // would turn a slow start under load into a timeout.
        let d = d.with_timeout(Duration::from_secs(20));
        assert_eq!(
            d.decode_image(&png, 8).await.unwrap_err(),
            DecodeError::Crashed,
            "{name}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn a_program_that_is_no_decoder_is_unavailable() {
    for exe in ["/nonexistent/whinchat-decoder", "/bin/true", "/bin/cat"] {
        let d = Decoder::new(exe).with_timeout(Duration::from_millis(500));
        assert_eq!(
            d.decode_image(b"x", 8).await.unwrap_err(),
            DecodeError::Unavailable,
            "{exe}"
        );
    }
}

/// Numbers for docs/sandbox.md.
/// cargo test -p whinchat-decoder --release --test decoder -- --ignored --nocapture
#[tokio::test]
#[ignore = "benchmark: run by hand with --release"]
async fn decode_throughput() {
    // Spawn to first answer, on a new process each time.
    let tiny = encoded(&picture(8, 8), F::Png);
    let mut starts = Vec::new();
    let mut idle_rss = String::new();
    for _ in 0..10 {
        let d = decoder();
        let t = Instant::now();
        d.decode_image(&tiny, 8).await.unwrap();
        starts.push(t.elapsed());
        let pid = d.process_id().await.unwrap();
        idle_rss = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .unwrap()
            .lines()
            .find(|l| l.starts_with("VmRSS"))
            .unwrap()
            .to_string();
    }
    starts.sort();
    println!(
        "decoder start (spawn to first answer): median {:.2} ms, max {:.2} ms; idle {idle_rss}",
        starts[5].as_secs_f64() * 1e3,
        starts[9].as_secs_f64() * 1e3
    );
    let d = decoder();
    let img = picture(1732, 1155); // 2.0 megapixels
    let png = encoded(&img, F::Png);
    let jpeg = encoded(&img, F::Jpeg);
    d.decode_image(&png, 256).await.unwrap();
    for (name, bytes) in [("PNG", &png), ("JPEG", &jpeg)] {
        let mut times = Vec::new();
        for _ in 0..10 {
            let t = Instant::now();
            d.decode_image(bytes, 256).await.unwrap();
            times.push(t.elapsed());
        }
        times.sort();
        let med = times[times.len() / 2];
        println!(
            "decode 2.0 MP {name} ({} KiB) to 256 px: median {:.1} ms ({:.0} MP/s), max {:.1} ms",
            bytes.len() / 1024,
            med.as_secs_f64() * 1e3,
            2.0 / med.as_secs_f64(),
            times[9].as_secs_f64() * 1e3
        );
    }
    let pid = d.process_id().await.unwrap();
    let rss = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap()
        .lines()
        .find(|l| l.starts_with("VmHWM"))
        .unwrap()
        .to_string();
    println!("decoder after the runs: {rss}");
}

// --- answers that break the promises of the decoder ------------------------

/// A fake decoder that says `Ready` and then answers its first request with
/// `response` (request id 1).
fn lying(name: &str, response: Response) -> (PathBuf, Decoder) {
    let dir = fake_dir(name);
    let frame = encode(&ResponseFrame { id: 1, response }, MAX_RESPONSE_BYTES).unwrap();
    std::fs::write(dir.join("reply.bin"), frame).unwrap();
    let (dir, d) = fake(
        name,
        // It reads what it is sent: a fake that never reads blocks the sender once the pipe is
        // full, and a pipe can be one page small when the user holds many (pipe-user-pages-soft).
        &format!("cat '{}/reply.bin'\nexec cat >/dev/null", dir.display()),
    );
    // The answer comes at once, so a long limit costs nothing; the short one of `fake`
    // turned a slow start under load into `Unavailable` (seen on a busy CI runner).
    let d = d.with_timeout(Duration::from_secs(20));
    (dir, d)
}

#[tokio::test]
async fn a_decoder_that_breaks_its_limits_is_not_believed() {
    use whinchat_ipc::decoder::{AttachmentCheck, DecodedImage, LinkPreview};
    let png = encoded(&picture(8, 8), F::Png);
    let image = |width, height, bytes: Vec<u8>| {
        Response::Image(DecodedImage {
            format: ImageFormat::Png,
            source_width: 8,
            source_height: 8,
            width,
            height,
            png: bytes,
        })
    };
    // The honest answer passes (control); a different size than the PNG says,
    // a size above `max_dim` and a file that is no PNG do not.
    let (dir, d) = lying("img-ok", image(8, 8, png.clone()));
    assert_eq!(d.decode_image(&png, 8).await.unwrap().width, 8);
    let _ = std::fs::remove_dir_all(dir);
    for (name, resp) in [
        ("img-size", image(4, 4, png.clone())),
        ("img-big", image(8, 8, png.clone())),
        ("img-junk", image(8, 8, vec![0; 64])),
    ] {
        let max = if name == "img-big" { 4 } else { 8 };
        let (dir, d) = lying(name, resp);
        assert_eq!(
            d.decode_image(&png, max).await.unwrap_err(),
            DecodeError::Crashed,
            "{name}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    let (dir, d) = lying(
        "preview",
        Response::Preview(LinkPreview {
            title: Some("t".repeat(100_000)),
            ..LinkPreview::default()
        }),
    );
    assert_eq!(
        d.link_preview(b"<p>").await.unwrap_err(),
        DecodeError::Crashed
    );
    let _ = std::fs::remove_dir_all(dir);
    let (dir, d) = lying(
        "attachment",
        Response::Attachment(AttachmentCheck {
            sniffed_mime: "text/plain".into(),
            kind: AttachmentKind::Other,
            matches_claim: true,
            executable: false,
            safe_name: "../../.ssh/authorized_keys".into(),
            size_ok: true,
        }),
    );
    assert_eq!(
        d.check_attachment("a", "text/plain", b"x", 1)
            .await
            .unwrap_err(),
        DecodeError::Crashed
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_decoder_gets_no_descriptor_of_its_parent() {
    // Listing the descriptors needs the switch off; a release build always sandboxes
    // (docs/sandbox.md), and a sandboxed process is not dumpable. The debug run checks it.
    if !whinchat_sandbox::developer_switch_compiled_in() {
        eprintln!(
            "SKIPPED the_decoder_gets_no_descriptor_of_its_parent: release build, WHINCHAT_SANDBOX is not read"
        );
        return;
    }
    // Leaks a descriptor without close-on-exec, as a careless library could.
    // SAFETY: opens /dev/null; the descriptor lives as long as this test process.
    let leaked = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
    assert!(leaked >= 3);
    // No sandbox: the process stays dumpable, so its descriptors can be listed.
    let d = Decoder::new(EXE).with_env("WHINCHAT_SANDBOX", "off");
    let png = encoded(&picture(8, 8), F::Png);
    d.decode_image(&png, 8).await.unwrap();
    let pid = d.process_id().await.expect("running");
    let open: Vec<i32> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    assert!(
        !open.contains(&leaked),
        "leaked descriptor {leaked} in {open:?}"
    );
    d.shutdown().await;
}

/// A chunk of `kind` with a correct CRC.
fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    let mut body = kind.to_vec();
    body.extend(data);
    out.extend(&body);
    out.extend(crc32(&body).to_be_bytes());
    out
}

/// `png` with `extra` chunks put in front of the first `IDAT`.
fn with_chunks_before_idat(png: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let at = png.windows(4).position(|w| w == b"IDAT").unwrap() - 4;
    let mut out = png[..at].to_vec();
    for c in extra {
        out.extend(c);
    }
    out.extend(&png[at..]);
    out
}

#[tokio::test]
async fn a_picture_whose_decoded_size_is_over_the_cap_is_refused_before_a_buffer_is_made() {
    let d = decoder();
    let t = Instant::now();
    // 8000 x 8000 is within the pixel limit (64 million), but 16 bits per channel make it
    // 512 MiB (RGBA) or 384 MiB (RGB), over the 256 MiB cap.
    for (depth, color) in [(16, 6), (16, 2)] {
        let e = d
            .decode_image(&png_claiming(8000, 8000, depth, color), 64)
            .await
            .unwrap_err();
        assert_eq!(
            e,
            DecodeError::Refused(Refusal::TooLarge),
            "{depth} {color}"
        );
    }
    assert!(t.elapsed() < Duration::from_secs(5));
    // The decoder is still there.
    assert!(
        d.decode_image(&encoded(&picture(8, 8), F::Png), 8)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_big_but_allowed_picture_decodes_within_the_memory_cap() {
    // 4096 x 4096 in 8-bit grey (16 MB decoded) from a tiny file: nothing near the limits.
    let d = decoder();
    let mut png = Vec::new();
    {
        use image::ImageEncoder as _;
        let plain = vec![7u8; 4096 * 4096];
        image::codecs::png::PngEncoder::new_with_quality(
            &mut png,
            image::codecs::png::CompressionType::Best,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&plain, 4096, 4096, image::ExtendedColorType::L8)
        .unwrap();
    }
    assert!(
        png.len() < 1024 * 1024,
        "the file is small, the picture is not"
    );
    let out = d.decode_image(&png, 256).await.unwrap();
    assert_eq!((out.source_width, out.source_height), (4096, 4096));
    assert_eq!((out.width, out.height), (256, 256));
}

#[tokio::test]
async fn metadata_chunks_cannot_make_a_small_picture_expensive() {
    let d = decoder();
    let plain = encoded(&picture(40, 30), F::Png);
    // 20 MiB of text and profile chunks, and animation chunks: dropped before decoding.
    let junk = vec![
        chunk(b"iCCP", &vec![0x41; 8 * 1024 * 1024]),
        chunk(b"zTXt", &vec![0x42; 8 * 1024 * 1024]),
        chunk(b"iTXt", &vec![0x43; 4 * 1024 * 1024]),
        chunk(b"acTL", &[0, 0, 0xff, 0xff, 0, 0, 0, 0]),
    ];
    let heavy = with_chunks_before_idat(&plain, &junk);
    assert!(heavy.len() > 20 * 1024 * 1024);
    let t = Instant::now();
    let out = d.decode_image(&heavy, 64).await.unwrap();
    assert_eq!((out.width, out.height), (40, 30));
    assert!(t.elapsed() < Duration::from_secs(10));
    // A flood of chunks is refused, not looked at one by one for ever.
    let flood: Vec<Vec<u8>> = (0..5000).map(|_| chunk(b"tEXt", b"k\0v")).collect();
    let e = d
        .decode_image(&with_chunks_before_idat(&plain, &flood), 64)
        .await
        .unwrap_err();
    assert_eq!(e, DecodeError::Refused(Refusal::TooLarge));
}

#[tokio::test]
async fn an_animation_with_many_frames_is_cut_to_the_first_one() {
    // A GIF of 1 x 1 pixel with 5000 frames: only the first is decoded.
    let mut gif = b"GIF89a".to_vec();
    gif.extend([1, 0, 1, 0, 0x80, 0, 0]); // 1 x 1, a global table of 2 colours
    gif.extend([0xff, 0, 0, 0, 0, 0xff]);
    for _ in 0..5000 {
        gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
    }
    gif.push(0x3b);
    let d = decoder();
    let t = Instant::now();
    let out = d.decode_image(&gif, 16).await.unwrap();
    assert_eq!(
        (out.format, out.width, out.height),
        (ImageFormat::Gif, 1, 1)
    );
    assert!(t.elapsed() < Duration::from_secs(5));
}

// --- link previews of pages the interface fetched --------------------------

const BASE: &str = "https://news.example.invalid/story/1";

#[tokio::test]
async fn parse_preview_runs_in_the_sandbox_and_resolves_the_picture() {
    let d = decoder();
    let page = br#"<head><title>Plain</title>
        <meta property="og:title" content="Story &lt;b&gt;">
        <meta property="og:site_name" content="News">
        <meta property="og:image" content="/img/a.png"></head>"#;
    let p = d.parse_preview(page, b"", BASE).await.unwrap();
    assert_eq!(p.preview.title.as_deref(), Some("Story <b>"));
    assert_eq!(p.preview.site_name.as_deref(), Some("News"));
    assert_eq!(
        p.preview.image_url.as_deref(),
        Some("https://news.example.invalid/img/a.png")
    );
    assert!(p.image.is_none());
    // The second call of a preview: the picture only.
    let png = encoded(&picture(600, 400), F::Png);
    let q = d.parse_preview(b"", &png, BASE).await.unwrap();
    let img = q.image.unwrap();
    assert!(img.width <= 240 && img.height <= 240 && img.width > 0);
    if sandbox_possible() {
        let r = d.sandbox_report().await.unwrap();
        assert_eq!(r.profile, "decoder");
        assert!(r.net_ports.is_empty(), "{r:?}");
    }
}

#[tokio::test]
async fn parse_preview_refuses_hostile_input_and_lives_on() {
    let d = decoder();
    // Arguments are checked before a process starts.
    for (html, image, base) in [
        (&b""[..], &b""[..], BASE),
        (b"<title>x</title>", b"", ""),
        (b"<title>x</title>", b"", "http://news.example.invalid/"),
        (b"<title>x</title>", b"", "javascript:alert(1)"),
    ] {
        assert_eq!(
            d.parse_preview(html, image, base).await.unwrap_err(),
            DecodeError::BadArgument
        );
    }
    assert_eq!(
        d.parse_preview(&vec![b'a'; 1024 * 1024 + 1], b"", BASE)
            .await
            .unwrap_err(),
        DecodeError::BadArgument
    );
    assert!(d.sandbox_report().await.is_none(), "no process was started");
    // A base that passes the client check but that the decoder refuses with its type.
    assert_eq!(
        d.parse_preview(b"<p>", b"", "https://").await.unwrap_err(),
        DecodeError::Refused(Refusal::BadUrl)
    );
    // Hostile pages: the strings stay plain, javascript:/data: pictures never come out.
    let mut flood = String::from("<head>");
    for i in 0..10_000 {
        flood.push_str(&format!(r#"<meta name="x{i}" content="y">"#));
    }
    flood.push_str(
        r#"<meta property="og:image" content="javascript:alert(1)">
        <meta property="og:image" content="data:image/png;base64,AAAA">
        <meta property="og:title" content="ok&#x202e;&#0;"></head>"#,
    );
    let p = d.parse_preview(flood.as_bytes(), b"", BASE).await.unwrap();
    assert_eq!(p.preview.title.as_deref(), Some("ok\u{fffd}"));
    assert_eq!(p.preview.image_url, None);
    // Invalid UTF-8 and a bomb as the picture: refused or reported, the process lives on.
    let p = d
        .parse_preview(b"<title>\xff\xfe</title>", &png_bomb(60_000, 60_000), BASE)
        .await
        .unwrap();
    assert!(p.image.is_none());
    assert_eq!(p.image_error, Some(Refusal::TooLarge));
    let p = d
        .parse_preview(b"<title>t</title>", b"MZ\x90\0 not a picture", BASE)
        .await
        .unwrap();
    assert_eq!(p.image_error, Some(Refusal::Unsupported));
    assert_eq!(
        d.link_preview(b"<title>alive</title>")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("alive")
    );
}

#[tokio::test]
async fn a_decoder_that_lies_about_a_preview_is_not_believed() {
    use whinchat_ipc::decoder::{LinkPreview, ParsedPreview};
    let honest = ParsedPreview {
        preview: LinkPreview {
            title: Some("t".into()),
            ..LinkPreview::default()
        },
        ..ParsedPreview::default()
    };
    let (dir, d) = lying("pp-ok", Response::PreviewParsed(honest.clone()));
    assert_eq!(
        d.parse_preview(b"<p>", b"", BASE).await.unwrap(),
        honest.clone()
    );
    let _ = std::fs::remove_dir_all(dir);
    // A picture although none was sent; an `http` picture address; a picture that is no PNG.
    let png = encoded(&picture(8, 8), F::Png);
    let junk = DecodedImageBuilder::junk();
    for (name, bad, send) in [
        (
            "pp-url",
            ParsedPreview {
                preview: LinkPreview {
                    image_url: Some("javascript:alert(1)".into()),
                    ..LinkPreview::default()
                },
                ..ParsedPreview::default()
            },
            &b""[..],
        ),
        (
            "pp-long",
            ParsedPreview {
                preview: LinkPreview {
                    title: Some("t".repeat(100_000)),
                    ..LinkPreview::default()
                },
                ..ParsedPreview::default()
            },
            &b""[..],
        ),
        (
            "pp-unasked",
            ParsedPreview {
                image: Some(junk.clone()),
                ..ParsedPreview::default()
            },
            &b""[..],
        ),
        (
            "pp-junk",
            ParsedPreview {
                image: Some(junk),
                ..ParsedPreview::default()
            },
            &png[..],
        ),
    ] {
        let (dir, d) = lying(name, Response::PreviewParsed(bad));
        let html: &[u8] = if send.is_empty() { b"<p>" } else { b"" };
        assert_eq!(
            d.parse_preview(html, send, BASE).await.unwrap_err(),
            DecodeError::Crashed,
            "{name}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

struct DecodedImageBuilder;

impl DecodedImageBuilder {
    fn junk() -> whinchat_ipc::decoder::DecodedImage {
        whinchat_ipc::decoder::DecodedImage {
            format: ImageFormat::Png,
            source_width: 8,
            source_height: 8,
            width: 8,
            height: 8,
            png: vec![0; 64],
        }
    }
}

// --- voice messages ---

const VOICE: &[u8] = include_bytes!("data/tone_mono_voip.opus");

#[tokio::test]
async fn a_voice_message_is_decoded_and_a_recording_encoded_in_the_sandbox() {
    let d = decoder();
    let v = d.decode_voice(VOICE).await.unwrap();
    assert!((990..=1015).contains(&v.duration_ms), "{}", v.duration_ms);
    assert_eq!(v.pcm.len() % 2, 0);
    let pcm: Vec<u8> = (0..48_000u32 * 2)
        .flat_map(|i| (((i as f32 / 20.0).sin() * 8000.0) as i16).to_le_bytes())
        .collect();
    let e = d.encode_voice(&pcm[..96_000]).await.unwrap();
    assert!(e.ogg.starts_with(b"OggS") && e.duration_ms == 1000);
    // The same process still serves images afterwards.
    d.decode_image(&encoded(&picture(8, 8), F::Png), 8)
        .await
        .unwrap();
    if sandbox_possible() {
        let r = d.sandbox_report().await.unwrap();
        assert_eq!(r.profile, "decoder");
        assert_eq!(r.seccomp, SeccompState::Kill, "{r:?}");
    }
}

#[tokio::test]
async fn hostile_voice_input_is_refused_and_the_decoder_lives_on() {
    use whinchat_ipc::decoder::{MAX_RECORD_PCM_BYTES, MAX_VOICE_BYTES};
    let d = decoder();
    assert_eq!(
        d.decode_voice(&[]).await.unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.decode_voice(&vec![0; MAX_VOICE_BYTES + 1])
            .await
            .unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.decode_voice(b"OggS junk").await.unwrap_err(),
        DecodeError::Refused(Refusal::Malformed)
    );
    assert_eq!(
        d.decode_voice(b"not ogg at all").await.unwrap_err(),
        DecodeError::Refused(Refusal::Unsupported)
    );
    assert_eq!(
        d.encode_voice(&[0; 5]).await.unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.encode_voice(&vec![0; MAX_RECORD_PCM_BYTES + 2])
            .await
            .unwrap_err(),
        DecodeError::BadArgument
    );
    // Every damaged copy of a real file ends in an answer, never in a dead process.
    for i in (0..VOICE.len()).step_by(97) {
        let mut b = VOICE.to_vec();
        b[i] ^= 0x5a;
        assert!(d.decode_voice(&b).await.is_err());
    }
    assert!(d.decode_voice(VOICE).await.is_ok());
}

#[tokio::test]
async fn a_decoder_that_lies_about_a_voice_is_not_believed() {
    use whinchat_ipc::decoder::{DecodedVoice, EncodedVoice, VOICE_RATE};
    let ok = |pcm_len: usize, ms: u32, rate: u32, peaks: usize| {
        Response::Voice(DecodedVoice {
            duration_ms: ms,
            sample_rate: rate,
            pcm: vec![0; pcm_len],
            peaks: vec![0; peaks],
        })
    };
    // 24 000 samples are exactly 1000 ms.
    let (dir, d) = lying("voice-ok", ok(48_000, 1000, VOICE_RATE, 64));
    assert_eq!(d.decode_voice(VOICE).await.unwrap().duration_ms, 1000);
    let _ = std::fs::remove_dir_all(dir);
    for (name, resp) in [
        ("voice-len", ok(48_000, 2000, VOICE_RATE, 64)),
        ("voice-odd", ok(47_999, 1000, VOICE_RATE, 64)),
        ("voice-rate", ok(48_000, 1000, 44_100, 64)),
        ("voice-peaks", ok(48_000, 1000, VOICE_RATE, 65)),
        (
            "voice-ogg",
            Response::VoiceEncoded(EncodedVoice {
                ogg: b"RIFF".to_vec(),
                duration_ms: 1,
                peaks: vec![],
            }),
        ),
    ] {
        let (dir, d) = lying(name, resp);
        let got = if name == "voice-ogg" {
            // More than a pipe holds (64 KiB): the request must not depend on the pipe size.
            d.encode_voice(&vec![0; 96_000]).await.map(|_| ())
        } else {
            d.decode_voice(VOICE).await.map(|_| ())
        };
        assert_eq!(got.unwrap_err(), DecodeError::Crashed, "{name}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn a_qr_code_is_read_in_the_sandbox_from_a_frame_and_from_a_picture() {
    let d = decoder();
    let png = include_bytes!("../../../fuzz/seeds/decoder_qr/key-code.png");
    let text = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567&uid=Demo%20Bob";
    assert_eq!(d.scan_qr_image(png).await.unwrap().as_deref(), Some(text));
    // The same picture as a grey frame, as the camera of the scan dialog sends it.
    let grey = image::load_from_memory(png).unwrap().to_luma8();
    let (w, h) = grey.dimensions();
    assert_eq!(
        d.scan_qr(w, h, grey.as_raw()).await.unwrap().as_deref(),
        Some(text)
    );
    // A frame without a code, and arguments that never reach the process.
    assert_eq!(d.scan_qr(64, 64, &[200; 64 * 64]).await.unwrap(), None);
    assert_eq!(
        d.scan_qr(64, 64, &[0; 10]).await.unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.scan_qr(1921, 1081, &vec![0; 1921 * 1081])
            .await
            .unwrap_err(),
        DecodeError::BadArgument
    );
    assert_eq!(
        d.scan_qr_image(&[]).await.unwrap_err(),
        DecodeError::BadArgument
    );
    assert!(d.scan_qr_image(b"no picture").await.is_err());
    // The process lives on.
    assert!(d.scan_qr_image(png).await.unwrap().is_some());
}
