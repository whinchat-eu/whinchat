// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The attachment calls of the trait against the local mock service: what
//! goes out, what comes back, and what is refused. Nothing leaves the
//! machine.

use futures::StreamExt;
use serde_json::{Value, json};
use whinchat_protocol::{
    AttachmentChunk, AttachmentId, AttachmentKind, AttachmentSource, AttachmentUpload, CHUNK_BYTES,
    ErrorKind, MAX_ATTACHMENT_BYTES, PrivacySettings, Result,
};

use super::*;
use crate::datasheet::corp_sheet;
use crate::test_support::{ME_OID, MockServer, Reply};
use crate::traffic::TrafficLog;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const THREAD: &str = "19:attach-1@thread.v2";
const OBJECT: &str = "https://contoso-my.sharepoint.com/personal/x/Documents/pic.png";
const PREVIEW: &str = "https://eu-api.asm.skype.com/v1/objects/0-eu-d1-abc/views/imgo";

fn guard() -> Guard {
    Guard::new(corp_sheet(), TrafficLog::new())
}

fn png(len: usize) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.resize(len, 7);
    v
}

fn file(name: &str, object: &str) -> FileAttachment {
    FileAttachment {
        name: name.into(),
        file_type: name.rsplit('.').next().unwrap_or_default().into(),
        object_url: object.into(),
        share_url: String::new(),
        item_id: String::new(),
        location: String::new(),
        site_url: String::new(),
        preview_url: String::new(),
        preview_width: 0,
        preview_height: 0,
        preview_local: String::new(),
        share_id: String::new(),
    }
}

fn id_of(f: &FileAttachment) -> AttachmentId {
    infos(std::slice::from_ref(f))[0].id.clone()
}

async fn collect(
    stream: BoxStream<'static, Result<AttachmentChunk>>,
) -> (Vec<AttachmentChunk>, Option<Error>) {
    let mut stream = stream;
    let mut chunks = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(c) => chunks.push(c),
            Err(e) => return (chunks, Some(e)),
        }
    }
    (chunks, None)
}

fn joined(chunks: &[AttachmentChunk]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in chunks {
        assert_eq!(c.offset, out.len() as u64, "offsets run on");
        assert!(c.data.len() <= CHUNK_BYTES);
        out.extend_from_slice(&c.data);
    }
    out
}

// --- Listing ---------------------------------------------------------------

#[test]
fn a_message_lists_its_files_with_safe_names_and_ids_that_fetch_nothing() {
    let mut with_preview = file("pic.png", OBJECT);
    with_preview.preview_url = PREVIEW.into();
    let list = infos(&[
        file("../../etc/passwd\u{202E}gpj.exe", OBJECT),
        with_preview,
        file("notes.docx", OBJECT),
        file("tool.bin", OBJECT),
        file("Link", "https://contoso.sharepoint.com/x"),
        FileAttachment {
            file_type: "deeplink".into(),
            ..file("Tab", OBJECT)
        },
        file("nolink.txt", ""),
    ]);
    let names: Vec<_> = list.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "_.._etc_passwdgpj.exe",
            "pic.png",
            "notes.docx",
            "tool.bin",
            "Link"
        ]
    );
    assert_eq!(list[1].kind, AttachmentKind::Image);
    assert_eq!(list[1].mime, "image/png");
    assert!(list[1].thumbnail_available);
    assert!(
        list[2].thumbnail_available,
        "office files have one at Graph"
    );
    assert!(!list[3].thumbnail_available && list[3].kind == AttachmentKind::Other);
    assert!(list.iter().all(|a| a.size.is_none()));
    // The ids are distinct and read back.
    let ids: std::collections::BTreeSet<_> = list.iter().map(|a| a.id.0.clone()).collect();
    assert_eq!(ids.len(), list.len());
    let back = Target::parse(&list[1].id).unwrap();
    assert_eq!(
        (back.source.as_str(), back.preview.as_str()),
        (OBJECT, PREVIEW)
    );
    assert_eq!(back.ext, "png");
}

/// Every id a listing gives is one the downloads read back: endings
/// `Target::parse` refuses, previews that don't fit and over-long records
/// don't make a file that lists but never loads.
#[test]
fn every_listed_id_reads_back() {
    let long = format!("{OBJECT}?{}", "q".repeat(5000));
    let mut files: Vec<FileAttachment> = [
        "a.code-workspace",
        "bild.jpg_large",
        "x.c++",
        "x.sublime-workspace",
        "x.über",
        "x.abcdefghijklmnopq",
        "pic.PNG",
    ]
    .iter()
    .map(|n| file(n, OBJECT))
    .collect();
    let mut odd_preview = file("p.png", OBJECT);
    odd_preview.preview_url = format!("{PREVIEW}\nx");
    let mut long_preview = file("q.png", &long);
    long_preview.preview_url = long.clone();
    files.extend([odd_preview, long_preview]);
    let list = infos(&files);
    assert_eq!(list.len(), files.len());
    for a in &list {
        let t = Target::parse(&a.id).unwrap_or_else(|_| panic!("{} doesn't read back", a.name));
        assert!(!t.preview.contains('\n'));
    }
    assert_eq!(Target::parse(&list[6].id).unwrap().ext, "png");
    // A source no id can hold isn't listed.
    let too_long = format!("{OBJECT}?{}", "q".repeat(9000));
    let broken = format!("{OBJECT}\nx");
    assert!(infos(&[file("big.txt", &too_long), file("nl.txt", &broken)]).is_empty());
}

#[test]
fn ids_from_outside_are_read_strictly() {
    let id = |s: &str| AttachmentId(s.into());
    for bad in [
        "",
        "t1:",
        "t2:aGVsbG8",
        "t1:!!!not-base64",
        "plain",
        // Valid base64 of text with too few or too many parts, or a bad ending.
        &format!(
            "t1:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("a\nb")
        ),
        &format!(
            "t1:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("a\nb\nc\nd")
        ),
        &format!(
            "t1:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("\n\npng")
        ),
        &format!(
            "t1:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("https://x\n\n../")
        ),
    ] {
        let e = Target::parse(&id(bad)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::NotFound, "{bad}");
    }
}

// --- Downloading -----------------------------------------------------------

#[tokio::test]
async fn a_download_comes_in_numbered_chunks_of_at_most_64_kib() {
    let server = MockServer::start();
    let client = server.sign_in();
    let body = png(300_000);
    let sent = body.clone();
    server.on("GET", &format!("{GRAPH}/shares/u!"), move |_| {
        Reply::bytes(200, "image/png", sent.clone())
    });
    let f = file("pic.png", OBJECT);
    let stream = fetch(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(stream).await;
    assert!(err.is_none());
    assert_eq!(joined(&chunks), body);
    assert!(chunks.len() >= 5);
    let req = &server.requests()[0];
    assert_eq!(
        req.path(),
        format!("/v1.0/shares/u!{}/driveItem/content", {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(OBJECT)
        })
    );
    assert_eq!(req.header("authorization"), Some("Bearer test-graph"));
}

#[tokio::test]
async fn nothing_is_fetched_by_listing_and_one_request_by_a_download() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", GRAPH, |_| Reply::bytes(200, "image/png", png(100)));
    let f = file("pic.png", OBJECT);
    let _ = infos(std::slice::from_ref(&f));
    assert!(server.requests().is_empty());
    let _ = fetch(&client, &guard(), &id_of(&f), 1 << 20).await.unwrap();
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_file_above_the_limit_fails_before_the_first_byte() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::bytes(200, "image/png", png(10_000))
    });
    let f = file("pic.png", OBJECT);
    // The caller's limit is lower than the announced size.
    let e = fetch(&client, &guard(), &id_of(&f), 9_999)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // Exactly at it, the file comes.
    let s = fetch(&client, &guard(), &id_of(&f), 10_000).await.unwrap();
    assert_eq!(joined(&collect(s).await.0).len(), 10_000);
    // A limit of zero takes nothing.
    let e = fetch(&client, &guard(), &id_of(&f), 0).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn a_truncated_transfer_is_an_error_not_a_short_file() {
    let server = MockServer::start();
    let client = server.sign_in();
    // The server announces 200 000 bytes and breaks off after 70 000.
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::bytes(200, "image/png", png(70_000)).declared_length(200_000)
    });
    let f = file("pic.png", OBJECT);
    let s = fetch(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    let e = err.expect("the stream ends with an error");
    assert!(e.is_retryable(), "{e}");
    assert!(joined(&chunks).len() < 200_000);
    // The error is the last item: the stream is over.
}

#[tokio::test]
async fn a_type_that_the_content_does_not_have_is_refused() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::bytes(
            200,
            "image/png",
            b"<!DOCTYPE html><html><script>steal()</script></html>".to_vec(),
        )
    });
    let f = file("pic.png", OBJECT);
    let s = fetch(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    assert!(chunks.is_empty(), "no byte of it comes out");
    assert_eq!(err.unwrap().kind(), ErrorKind::InvalidInput);
    // A generic type takes the claim of the name's ending: a PNG named
    // like a PNG but holding a program is refused too.
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::bytes(
            200,
            "application/octet-stream",
            b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0padding padding".to_vec(),
        )
    });
    let s = fetch(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    assert_eq!(collect(s).await.1.unwrap().kind(), ErrorKind::InvalidInput);
    // The same bytes under an unknown name and a generic type are not judged.
    let other = file("tool.bin", OBJECT);
    let s = fetch(&client, &guard(), &id_of(&other), u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    assert!(err.is_none() && !chunks.is_empty());
}

#[tokio::test]
async fn service_errors_map_to_error_kinds() {
    let server = MockServer::start();
    let client = server.sign_in();
    let f = file("pic.png", OBJECT);
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (413, ErrorKind::InvalidInput),
        (429, ErrorKind::RateLimited),
        (507, ErrorKind::Service),
        (503, ErrorKind::Network),
    ] {
        server.on("GET", &format!("{GRAPH}/shares/u!"), move |_| {
            Reply::text(status, "secret body with an id 123")
        });
        let e = fetch(&client, &guard(), &id_of(&f), u64::MAX)
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind(), kind, "{status}");
        assert!(!e.message().contains("secret body"), "{}", e.message());
    }
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::status(302).header("location", "https://evil.example/steal")
    });
    server.on("GET", "https://evil.example/", |_| {
        Reply::bytes(200, "image/png", png(100))
    });
    let f = file("pic.png", OBJECT);
    let result = fetch(&client, &guard(), &id_of(&f), u64::MAX).await;
    assert!(result.is_err(), "the redirect's answer is no file");
    assert!(
        server
            .requests()
            .iter()
            .all(|r| !r.url.starts_with("https://evil.example")),
        "nothing was sent to the other host"
    );
}

#[tokio::test]
async fn a_third_party_address_is_refused_before_any_request() {
    let server = MockServer::start();
    let client = server.sign_in();
    let g = guard();
    for url in [
        "https://evil.example/pic.png",
        "https://contoso.sharepoint.com.evil.example/pic.png",
        "https://evilsharepoint.com/pic.png",
        "https://giphy.com/x.gif",
        "https://graph.microsoft.com/v1.0/me",
        "https://127.0.0.1/x",
    ] {
        let id = id_of(&file("pic.png", url));
        for thumb in [false, true] {
            let e = if thumb {
                fetch_thumbnail(&client, &g, &id, u64::MAX)
                    .await
                    .err()
                    .unwrap()
            } else {
                fetch(&client, &g, &id, u64::MAX).await.err().unwrap()
            };
            assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{url}");
            assert!(e.message().contains("Refused"), "{}", e.message());
        }
    }
    // Plain http is no address of a file.
    // (infos only lists https addresses, so this id is made by hand.)
    assert!(infos(&[file("pic.png", "http://contoso.sharepoint.com/x.png")]).is_empty());
    let hand = Target {
        source: "http://contoso.sharepoint.com/x.png".into(),
        preview: String::new(),
        ext: "png".into(),
    }
    .id();
    let e = fetch(&client, &g, &hand, 10).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn the_attachments_switch_stops_every_call() {
    let server = MockServer::start();
    let client = server.sign_in();
    let g = guard();
    g.set_privacy(PrivacySettings {
        disabled_features: ["attachments".to_string()].into(),
        ..PrivacySettings::default()
    });
    let id = id_of(&file("pic.png", OBJECT));
    let e = fetch(&client, &g, &id, 100).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let e = fetch_thumbnail(&client, &g, &id, 100).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let up = AttachmentUpload {
        voice: None,
        name: "a.txt".into(),
        mime: String::new(),
        size: 1,
        bytes_source: AttachmentSource::Inline(vec![1]),
    };
    let e = send(&client, &g, THREAD, &up).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(server.requests().is_empty());
}

// --- Thumbnails ------------------------------------------------------------

#[tokio::test]
async fn a_thumbnail_comes_from_graph_and_must_be_a_bitmap() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/shares/"), |_| {
        Reply::bytes(
            200,
            "image/jpeg",
            b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0".to_vec(),
        )
    });
    let f = file("pic.png", OBJECT);
    let s = fetch_thumbnail(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    assert!(err.is_none() && joined(&chunks).starts_with(b"\xff\xd8"));
    let req = &server.requests()[0];
    assert!(
        req.path()
            .ends_with("/driveItem/thumbnails/0/c960x540/content"),
        "{}",
        req.path()
    );

    // Something that is not a picture is no thumbnail, whatever it says.
    for body in [
        &b"<svg xmlns='http://www.w3.org/2000/svg'/>"[..],
        b"<html>",
        b"MZ\x90\0",
        b"",
    ] {
        let body = body.to_vec();
        server.on("GET", &format!("{GRAPH}/shares/"), move |_| {
            Reply::bytes(200, "image/jpeg", body.clone())
        });
        let s = fetch_thumbnail(&client, &guard(), &id_of(&f), u64::MAX)
            .await
            .unwrap();
        let (chunks, err) = collect(s).await;
        assert!(chunks.is_empty());
        assert_eq!(err.unwrap().kind(), ErrorKind::InvalidInput);
    }
    // None at Graph: not found.
    server.on("GET", &format!("{GRAPH}/shares/"), |_| Reply::status(404));
    let e = fetch_thumbnail(&client, &guard(), &id_of(&f), 100)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn a_preview_in_the_media_store_is_read_up_to_the_limit() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", PREVIEW, |_| {
        Reply::bytes(200, "image/png", png(5_000))
    });
    let mut f = file("pic.png", OBJECT);
    f.preview_url = PREVIEW.into();
    let s = fetch_thumbnail(&client, &guard(), &id_of(&f), u64::MAX)
        .await
        .unwrap();
    assert_eq!(joined(&collect(s).await.0), png(5_000));
    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("skype_token test-skype")
    );
    let e = fetch_thumbnail(&client, &guard(), &id_of(&f), 4_999)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // A preview address that is on a host of the sheet but not the media
    // store is not used.
    f.preview_url = "https://contoso.sharepoint.com/v1/objects/x/views/imgo".into();
    let e = fetch_thumbnail(&client, &guard(), &id_of(&f), 100)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
}

// --- Sending ---------------------------------------------------------------

/// The mocks of an upload into a one-to-one chat: the item, the member
/// lookup, the invitation, the item's details and the message.
fn mock_chat_upload(server: &MockServer, put_prefix: &str) {
    let web = "https://contoso-my.sharepoint.com/personal/x/Documents/Microsoft%20Teams%20Chat%20Files/a.txt";
    server.json(
        "PUT",
        put_prefix,
        201,
        json!({ "id": "ITEM1", "name": "a.txt" }),
    );
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        200,
        json!({ "members": [{ "id": format!("8:orgid:{ME_OID}") }] }),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/me/drive/items/ITEM1?"),
        200,
        json!({ "id": "ITEM1", "name": "a.txt", "webUrl": web,
                "sharepointIds": { "siteUrl": "https://contoso-my.sharepoint.com/personal/x/",
                                   "listItemUniqueId": "00000000-0000-4000-8000-000000000030" } }),
    );
    server.json(
        "POST",
        &format!("{CHAT}/v1/users/ME/conversations/"),
        201,
        json!({ "OriginalArrivalTime": 1 }),
    );
}

fn upload(name: &str, source: AttachmentSource, size: u64) -> AttachmentUpload {
    AttachmentUpload {
        voice: None,
        name: name.into(),
        mime: "text/plain".into(),
        size,
        bytes_source: source,
    }
}

fn staged(name: &str, bytes: &[u8]) -> String {
    let dir = staging_dir().unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_small_file_goes_up_and_is_posted_with_a_safe_name() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_chat_upload(&server, &format!("{GRAPH}/me/drive/root:/"));
    let up = upload(
        "../../etc/a\u{202E}.txt",
        AttachmentSource::Inline(b"hello".to_vec()),
        5,
    );
    send(&client, &guard(), THREAD, &up).await.unwrap();
    let put = server.requests_to(&format!("{GRAPH}/me/drive/root:/"));
    assert_eq!(put.len(), 1);
    assert_eq!(put[0].body, b"hello");
    assert_eq!(
        put[0].path(),
        "/v1.0/me/drive/root:/Microsoft%20Teams%20Chat%20Files/_.._etc_a.txt:/content"
    );
    let posts = server.requests_to(&format!("{CHAT}/v1/users/ME/conversations/"));
    let body = posts.iter().find(|r| r.method == "POST").unwrap().json();
    let files: Value = serde_json::from_str(body["properties"]["files"].as_str().unwrap()).unwrap();
    assert_eq!(files.as_array().unwrap().len(), 1);
    assert_eq!(files[0]["fileInfo"]["itemId"], "ITEM1");
}

#[tokio::test]
async fn the_limit_and_the_declared_size_are_checked_before_anything_is_read() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_chat_upload(&server, &format!("{GRAPH}/me/drive/root:/"));
    let g = guard();
    // Above the limit: refused though the file is not even there.
    let up = upload(
        "big.bin",
        AttachmentSource::Path("/nonexistent/never-opened".into()),
        MAX_ATTACHMENT_BYTES + 1,
    );
    let e = send(&client, &g, THREAD, &up).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // An inline buffer that is not the announced size, or above 1 MiB.
    for (bytes, size) in [
        (vec![1u8; 3], 5u64),
        (vec![1; 5], 3),
        (vec![1; MAX_INLINE_BYTES + 1], (MAX_INLINE_BYTES + 1) as u64),
    ] {
        let e = send(
            &client,
            &g,
            THREAD,
            &upload("a.txt", AttachmentSource::Inline(bytes), size),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
    }
    // A file that is not the announced size.
    let path = staged("size-differs.txt", b"12345");
    let e = send(
        &client,
        &g,
        THREAD,
        &upload("a.txt", AttachmentSource::Path(path), 4),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(server.requests().is_empty(), "no request was made");
}

#[tokio::test]
async fn only_files_inside_the_staging_folder_are_read() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_chat_upload(&server, &format!("{GRAPH}/me/drive/root:/"));
    let g = guard();
    let staging = staging_dir().unwrap();
    let outside = staging.parent().unwrap().join("outside-secret.txt");
    std::fs::write(&outside, b"secret").unwrap();
    #[cfg(unix)]
    let link = {
        let link = staging.join("link-out.txt");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        link
    };
    let mut paths = vec![
        outside.to_string_lossy().into_owned(),
        "../outside-secret.txt".to_string(),
        "/etc/hostname".to_string(),
        format!("{}/../outside-secret.txt", staging.display()),
    ];
    #[cfg(unix)]
    paths.push(link.to_string_lossy().into_owned());
    for p in paths {
        let e = send(
            &client,
            &g,
            THREAD,
            &upload("a.txt", AttachmentSource::Path(p.clone()), 6),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{p}");
        assert!(!e.message().contains("secret"));
    }
    // A missing file inside the folder is not found.
    let e = send(
        &client,
        &g,
        THREAD,
        &upload("a.txt", AttachmentSource::Path("missing.txt".into()), 1),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert!(server.requests().is_empty());
    // A folder is no file.
    let e = send(
        &client,
        &g,
        THREAD,
        &upload(
            "a.txt",
            AttachmentSource::Path(staging.to_string_lossy().into_owned()),
            1,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // A file of the folder, by a relative or an absolute path, goes.
    let path = staged("in-staging.txt", b"hello");
    send(
        &client,
        &g,
        THREAD,
        &upload("a.txt", AttachmentSource::Path(path), 5),
    )
    .await
    .unwrap();
    send(
        &client,
        &g,
        THREAD,
        &upload("a.txt", AttachmentSource::Path("in-staging.txt".into()), 5),
    )
    .await
    .unwrap();
    assert_eq!(
        server
            .requests_to(&format!("{GRAPH}/me/drive/root:/"))
            .len(),
        2
    );
    let _ = std::fs::remove_file(outside);
}

#[tokio::test]
async fn a_large_file_goes_up_in_chunks_and_a_failed_session_is_ended() {
    let server = MockServer::start();
    let client = server.sign_in();
    let data: Vec<u8> = (0..6 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let path = staged("large.bin", &data);
    let session = "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/uploadSession/s1";
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/"),
        200,
        json!({ "uploadUrl": session }),
    );
    // The second chunk fails.
    server.sequence(
        "PUT",
        session,
        vec![
            Reply::json(202, json!({})),
            Reply::json(500, json!({ "error": "x" })),
        ],
    );
    server.on("DELETE", session, |_| Reply::status(204));
    let up = upload("large.bin", AttachmentSource::Path(path), data.len() as u64);
    let e = send(&client, &guard(), THREAD, &up).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    // The chunks came one at a time; the half-made session is deleted.
    for _ in 0..200 {
        if !server
            .requests_to(session)
            .iter()
            .all(|r| r.method == "PUT")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let calls: Vec<_> = server
        .requests_to(session)
        .into_iter()
        .map(|r| r.method)
        .collect();
    assert_eq!(calls, ["PUT", "PUT", "DELETE"]);
    let puts = server.requests_to(session);
    assert_eq!(puts[0].body.len(), 5 * 1024 * 1024);
    assert!(
        puts[0].header("authorization").is_none(),
        "no token goes to the session"
    );
}

#[tokio::test]
async fn dropping_an_upload_ends_its_session() {
    let server = MockServer::start();
    let client = server.sign_in();
    let data = vec![9u8; 5 * 1024 * 1024 + 10];
    let path = staged("dropped.bin", &data);
    let session = "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/uploadSession/s2";
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/"),
        200,
        json!({ "uploadUrl": session }),
    );
    // The first chunk takes long: the caller gives up meanwhile.
    server.on("PUT", session, |_| {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        Reply::json(202, json!({}))
    });
    server.on("DELETE", session, |_| Reply::status(204));
    let g = guard();
    let up = upload(
        "dropped.bin",
        AttachmentSource::Path(path),
        data.len() as u64,
    );
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(400),
        send(&client, &g, THREAD, &up),
    )
    .await;
    assert!(result.is_err(), "the upload was still running");
    let mut deleted = false;
    for _ in 0..300 {
        if server
            .requests_to(session)
            .iter()
            .any(|r| r.method == "DELETE")
        {
            deleted = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(deleted, "the session was ended");
}

#[tokio::test]
async fn upload_errors_map_to_error_kinds() {
    let server = MockServer::start();
    let client = server.sign_in();
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    for (status, kind) in [
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (413, ErrorKind::InvalidInput),
        (507, ErrorKind::Service),
    ] {
        server.on("PUT", &format!("{GRAPH}/me/drive/root:/"), move |_| {
            Reply::text(status, "body with ids")
        });
        let e = send(&client, &guard(), THREAD, &up).await.unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
        assert!(!e.message().contains("body with ids"));
    }
}

#[tokio::test]
async fn a_channel_is_not_supported_and_nothing_is_sent() {
    let server = MockServer::start();
    let client = server.sign_in();
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    let e = send(&client, &guard(), "19:abc@thread.tacv2", &up)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert!(server.requests().is_empty());
}

// --- Data sheet ------------------------------------------------------------

#[test]
fn the_sheet_names_the_attachment_hosts_with_the_right_flags() {
    let sheet = corp_sheet();
    let flow = sheet
        .flows
        .iter()
        .find(|f| f.feature == "attachments")
        .expect("an attachments flow");
    assert!(flow.optional && !flow.third_party);
    assert!(
        flow.categories
            .contains(&whinchat_protocol::DataCategory::Files)
    );
    for h in [
        "*.sharepoint.com",
        "*.1drv.com",
        "*.svc.ms",
        "*.asm.skype.com",
        "*.asyncgw.teams.microsoft.com",
        "teams.public.onecdn.static.microsoft",
    ] {
        assert!(flow.hosts.iter().any(|x| x == h), "{h}");
    }
    // A tenant's SharePoint sites are named per tenant: the domain's
    // wildcard covers them, and nothing outside it.
    assert!(sheet.lists("contoso.sharepoint.com") && sheet.lists("contoso-my.sharepoint.com"));
    assert!(!sheet.lists("sharepoint.com.evil.example"));
}

#[tokio::test]
async fn a_file_that_changes_size_during_a_session_upload_never_completes_it() {
    let server = MockServer::start();
    let client = server.sign_in();
    let session = "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/uploadSession/s3";
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/"),
        200,
        json!({ "uploadUrl": session }),
    );
    server.json("PUT", session, 202, json!({}));
    server.on("DELETE", session, |_| Reply::status(204));
    let total = 6 * 1024 * 1024u64;
    let item_path = "/me/drive/root:/x:";
    // Longer than announced: the last chunk is not sent.
    let mut longer = std::io::Cursor::new(vec![1u8; total as usize + 5]);
    let e = files::upload_in_session(&client, item_path, &mut longer, total, "rename", &|_| {})
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("changed"), "{e:#}");
    assert_eq!(
        server
            .requests_to(session)
            .iter()
            .filter(|r| r.method == "PUT")
            .count(),
        1
    );
    // Shorter: the read fails.
    let mut shorter = std::io::Cursor::new(vec![1u8; total as usize - 5]);
    let e = files::upload_in_session(&client, item_path, &mut shorter, total, "rename", &|_| {})
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Reading the file"), "{e:#}");
}

// --- The shared contract of the backends -----------------------------------

#[tokio::test]
async fn the_backend_keeps_the_contract() {
    use whinchat_protocol::contract::{self, Fixture};
    use whinchat_protocol::{AccountId, ConversationId, MessageId};
    let server = MockServer::start();
    let conv_url = format!("{CHAT}/v1/users/ME/conversations/19%3Aattach-1%40thread.v2");
    let mine = json!({
        "id": "1800", "clientmessageid": "c1800", "messagetype": "RichText/Html",
        "contenttype": "Text", "content": "<p>mine</p>",
        "from": format!("{CHAT}/v1/users/ME/contacts/8:orgid:{ME_OID}"),
        "imdisplayname": "Demo Me", "conversationid": THREAD,
        "originalarrivaltime": "2026-11-01T10:00:00.000Z",
        "composetime": "2026-11-01T10:00:00.000Z",
    });
    mock_chat_upload(&server, &format!("{GRAPH}/me/drive/root:/"));
    server.json(
        "GET",
        &conv_url,
        200,
        json!({ "lastMessage": mine.clone() }),
    );
    let listed = mine.clone();
    server.on("GET", &format!("{conv_url}/messages"), move |r| {
        if r.url.contains("/messages/1800") {
            Reply::json(200, listed.clone())
        } else {
            Reply::json(200, json!({ "messages": [listed.clone()] }))
        }
    });
    server.json("PUT", &conv_url, 200, json!({}));
    server.json("DELETE", &conv_url, 200, json!({}));
    let body = png(3_000);
    let sent = body.clone();
    server.on("GET", &format!("{GRAPH}/shares/u!"), move |_| {
        Reply::bytes(200, "image/png", sent.clone())
    });
    let b = crate::corp_backend::CorpBackend::with_profile("contract").unwrap();
    b.instance().run(|| {
        crate::config::test_config::set(Some(crate::test_support::signed_in_config()));
    });
    // Reading the message list is the messages' own flow: with read receipts off the count
    // here still needs the newest message.
    let requests = || {
        server
            .requests()
            .iter()
            .filter(|r| !(r.method == "GET" && r.path().ends_with("/messages")))
            .count()
    };
    contract::all(&Fixture {
        backend: &b,
        account: AccountId(ME_OID.into()),
        conversation: ConversationId(THREAD.into()),
        own_message: MessageId("1800".into()),
        attachment: Some((id_of(&file("pic.png", OBJECT)), body)),
        requests: Some(&requests),
    })
    .await;
}
