// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Network tests for chat files: uploads, sharing, records, downloads.

use super::*;
use crate::test_support::{ME_OID, MockServer, Reply};
use serde_json::{Value, json};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const OTHER: &str = "00000000-0000-4000-8000-000000000003";

/// A new, empty folder of this test's own under the temp folder.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ost-test-files-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn b64(s: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s.as_bytes())
}

#[tokio::test]
async fn a_small_file_is_uploaded_shared_with_the_chat_and_recorded_as_teams_does() {
    let dir = scratch("small");
    let path = dir.join("notes #1.txt");
    std::fs::write(&path, b"hello").unwrap();
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "PUT",
        &format!("{GRAPH}/me/drive/root:/"),
        201,
        json!({ "id": "ITEM1", "name": "notes #1.txt" }),
    );
    server.json(
        "POST",
        &format!("{GRAPH}/$batch"),
        200,
        json!({ "responses": [{ "id": "0", "status": 200, "body": { "mail": "other@example.test" } }] }),
    );
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/items/ITEM1/invite"),
        200,
        json!({ "value": [{ "link": { "webUrl": "https://contoso-my.sharepoint.com/:t:/g/personal/x/abc" } }] }),
    );
    let web = "https://contoso-my.sharepoint.com/personal/x/Documents/Microsoft%20Teams%20Chat%20Files/notes%20%231.txt";
    server.json(
        "GET",
        &format!("{GRAPH}/me/drive/items/ITEM1?"),
        200,
        json!({ "id": "ITEM1", "name": "notes #1.txt", "webUrl": web,
                "sharepointIds": { "siteUrl": "https://contoso-my.sharepoint.com/personal/x/",
                                   "listItemUniqueId": "00000000-0000-4000-8000-000000000030" } }),
    );
    let chat = format!("19:{ME_OID}_{OTHER}@unq.gbl.spaces");
    let rec = upload_for_chat(&client, &chat, &path).await.unwrap();

    let put = server.requests_to(&format!("{GRAPH}/me/drive/root:/"));
    assert_eq!(put.len(), 1);
    assert_eq!(put[0].method, "PUT");
    assert_eq!(
        put[0].path(),
        "/v1.0/me/drive/root:/Microsoft%20Teams%20Chat%20Files/notes%20%231.txt:/content"
    );
    assert_eq!(
        put[0].query("@microsoft.graph.conflictBehavior").as_deref(),
        Some("rename")
    );
    assert_eq!(put[0].body, b"hello");
    assert_eq!(
        put[0].header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(put[0].header("authorization"), Some("Bearer test-graph"));
    // The other member (not us) is looked up through $batch.
    let batch = server.requests_to(&format!("{GRAPH}/$batch"));
    assert_eq!(batch.len(), 1);
    let reqs = batch[0].json()["requests"].clone();
    assert_eq!(reqs.as_array().unwrap().len(), 1);
    assert_eq!(
        reqs[0]["url"],
        format!("/users/{OTHER}?$select=mail,userPrincipalName")
    );
    let invite = server.requests_to(&format!("{GRAPH}/me/drive/items/ITEM1/invite"));
    assert_eq!(
        invite[0].json(),
        json!({ "recipients": [{ "email": "other@example.test" }], "roles": ["write"],
                "requireSignIn": true, "sendInvitation": false })
    );
    let details = server.requests_to(&format!("{GRAPH}/me/drive/items/ITEM1?"));
    assert_eq!(
        details[0].query("$select").as_deref(),
        Some("id,name,webUrl,sharepointIds")
    );

    assert_eq!(rec["itemid"], "00000000-0000-4000-8000-000000000030");
    assert_eq!(rec["id"], rec["itemid"]);
    assert_eq!(rec["fileName"], "notes #1.txt");
    assert_eq!(rec["fileType"], "txt");
    assert_eq!(rec["fileInfo"]["itemId"], "ITEM1");
    assert_eq!(rec["fileInfo"]["fileUrl"], web);
    assert_eq!(
        rec["fileInfo"]["shareUrl"],
        "https://contoso-my.sharepoint.com/:t:/g/personal/x/abc"
    );
    assert_eq!(
        rec["fileInfo"]["siteUrl"],
        "https://contoso-my.sharepoint.com/personal/x/"
    );
    assert_eq!(rec["baseUrl"], rec["fileInfo"]["siteUrl"]);
    assert_eq!(rec["objectUrl"], web);
    assert_eq!(rec["state"], "active");
    assert_eq!(rec["permissionScope"], "users");
    // The message's reader takes the record back as it was sent.
    let back = parse_files(&json!([rec]));
    assert_eq!(back[0].name, "notes #1.txt");
    assert_eq!(back[0].object_url, web);
    assert_eq!(
        back[0].site_url,
        "https://contoso-my.sharepoint.com/personal/x"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_group_chats_upload_keeps_the_files_own_address_when_no_one_can_be_shared_with() {
    let dir = scratch("group");
    let path = dir.join("report.pdf");
    std::fs::write(&path, b"%PDF-1.4").unwrap();
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        200,
        json!({ "members": [{ "id": format!("8:orgid:{ME_OID}") }, { "id": format!("8:orgid:{OTHER}") },
                            { "id": "28:bot-id" }] }),
    );
    // Graph's batch fails: the file is still sent, unshared.
    server.json(
        "POST",
        &format!("{GRAPH}/$batch"),
        500,
        json!({ "error": "x" }),
    );
    server.json(
        "PUT",
        &format!("{GRAPH}/me/drive/root:/"),
        200,
        json!({ "id": "ITEM2" }),
    );
    let web = "https://contoso-my.sharepoint.com/personal/x/Documents/report%201.pdf";
    server.json(
        "GET",
        &format!("{GRAPH}/me/drive/items/ITEM2?"),
        200,
        json!({ "id": "ITEM2", "name": "report 1.pdf", "webUrl": web }),
    );
    let rec = upload_for_chat(&client, "19:group-chat-1@thread.v2", &path)
        .await
        .unwrap();
    let thread = server.requests_to(&format!("{CHAT}/v1/threads/"));
    assert_eq!(thread.len(), 1);
    assert_eq!(
        thread[0].path(),
        "/v1/threads/19%3Agroup-chat-1%40thread.v2"
    );
    assert_eq!(thread[0].query("view").as_deref(), Some("msnp24Equivalent"));
    assert_eq!(
        thread[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    assert!(server.requests().iter().all(|r| !r.url.contains("/invite")));
    // OneDrive renamed it; the record names it so.
    assert_eq!(rec["fileName"], "report 1.pdf");
    assert_eq!(rec["fileType"], "pdf");
    assert_eq!(rec["fileInfo"]["shareUrl"], web);
    assert_eq!(rec["baseUrl"], "/");
    assert_eq!(rec["itemid"].as_str().unwrap().len(), 36);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_large_file_goes_up_in_chunks_through_an_upload_session() {
    let dir = scratch("large");
    let path = dir.join("big.bin");
    let total = 6 * 1024 * 1024;
    let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let server = MockServer::start();
    let client = server.sign_in();
    let upload = "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/uploadSession/sess1";
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/"),
        200,
        json!({ "uploadUrl": upload }),
    );
    server.sequence(
        "PUT",
        upload,
        vec![
            Reply::json(202, json!({ "nextExpectedRanges": ["5242880-"] })),
            Reply::json(201, json!({ "id": "BIG1", "name": "big.bin" })),
        ],
    );
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        200,
        json!({ "members": [{ "id": format!("8:orgid:{ME_OID}") }] }),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/me/drive/items/BIG1?"),
        200,
        json!({ "id": "BIG1", "name": "big.bin", "webUrl": "https://contoso-my.sharepoint.com/personal/x/Documents/big.bin" }),
    );
    let rec = upload_for_chat(&client, "19:large-1@thread.v2", &path)
        .await
        .unwrap();
    let session = server.requests_to(&format!("{GRAPH}/me/drive/root:/"));
    assert_eq!(session.len(), 1);
    assert_eq!(
        session[0].path(),
        "/v1.0/me/drive/root:/Microsoft%20Teams%20Chat%20Files/big.bin:/createUploadSession"
    );
    assert_eq!(
        session[0].json(),
        json!({ "item": { "@microsoft.graph.conflictBehavior": "rename" } })
    );
    let chunks = server.requests_to(upload);
    assert_eq!(chunks.len(), 2);
    assert_eq!(
        chunks[0].header("content-range"),
        Some("bytes 0-5242879/6291456")
    );
    assert_eq!(
        chunks[1].header("content-range"),
        Some("bytes 5242880-6291455/6291456")
    );
    // The session's address is pre-authorised: no token goes with it.
    assert!(chunks.iter().all(|c| c.header("authorization").is_none()));
    assert_eq!(chunks[0].body.len(), CHUNK);
    assert_eq!(chunks[1].body, data[CHUNK..]);
    assert_eq!(rec["fileInfo"]["itemId"], "BIG1");
    // No one else in the chat: no lookups, no invitation.
    assert!(server.requests_to(&format!("{GRAPH}/$batch")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upload_sessions_fail_clearly() {
    let dir = scratch("session-errors");
    let empty = dir.join("empty.txt");
    std::fs::write(&empty, b"").unwrap();
    let small = dir.join("small.txt");
    std::fs::write(&small, b"abc").unwrap();
    let server = MockServer::start();
    let client = server.sign_in();
    let item = "/me/drive/root:/Folder/x.txt:";

    let e = upload_file_in_session(&client, item, &empty)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("The file is empty"));
    assert!(server.requests().is_empty());

    let e = upload_file_in_session(&client, item, &dir.join("missing.txt"))
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Cannot read"));

    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/Folder/x.txt:/createUploadSession"),
        200,
        json!({}),
    );
    let e = upload_file_in_session(&client, item, &small)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("No upload URL"));

    let upload = "https://contoso-my.sharepoint.com/personal/x/_api/v2.0/uploadSession/fail";
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/Folder/x.txt:/createUploadSession"),
        200,
        json!({ "uploadUrl": upload }),
    );
    server.on("PUT", upload, |_| Reply::status(500));
    let e = upload_file_in_session_as(&client, item, &small, "fail")
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Upload failed: HTTP 500"));
    let posts = server.requests_to(&format!(
        "{GRAPH}/me/drive/root:/Folder/x.txt:/createUploadSession"
    ));
    assert_eq!(
        posts.last().unwrap().json()["item"]["@microsoft.graph.conflictBehavior"],
        "fail"
    );
    let put = server.requests_to(upload);
    assert_eq!(put[0].header("content-range"), Some("bytes 0-2/3"));
    assert_eq!(put[0].body, b"abc");

    // Graph refuses the session itself.
    server.json(
        "POST",
        &format!("{GRAPH}/me/drive/root:/Folder/x.txt:/createUploadSession"),
        507,
        json!({ "error": { "code": "quotaLimitReached" } }),
    );
    let e = upload_file_in_session(&client, item, &small)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("HTTP 507"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn uploads_refuse_what_is_not_a_sendable_file() {
    let dir = scratch("refuse");
    let server = MockServer::start();
    let client = server.sign_in();
    let chat = "19:refuse@thread.v2";
    let e = upload_for_chat(&client, chat, &dir).await.unwrap_err();
    assert!(format!("{e:#}").contains("Not a file"));
    let e = upload_for_chat(&client, chat, &dir.join("missing.txt"))
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Cannot read"));
    let e = upload_for_chat(&client, chat, Path::new("/"))
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("File has no name"));
    // A sparse file past the limit costs no disk.
    let huge = dir.join("huge.iso");
    std::fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    let e = upload_for_chat(&client, chat, &huge).await.unwrap_err();
    assert_eq!(format!("{e:#}"), "huge.iso is larger than 250 MB");
    assert!(server.requests().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_chats_other_people_are_read_from_the_chat_service() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        200,
        json!({ "members": [{ "id": format!("8:orgid:{ME_OID}") }, { "id": format!("8:orgid:{OTHER}") },
                            { "id": "8:live:.cid.abc" }, { "id": "28:bot" }, { "name": "no id" },
                            { "id": "8:orgid:not-an-oid!" }] }),
    );
    let mris = member_mris(&client, "19:people-1@thread.v2").await.unwrap();
    assert_eq!(
        mris,
        [
            format!("8:orgid:{OTHER}"),
            "8:live:.cid.abc".to_string(),
            "8:orgid:not-an-oid!".to_string()
        ]
    );
    // Only work accounts' object ids are kept for Graph.
    let oids = member_oids(&client, "19:people-1@thread.v2").await.unwrap();
    assert_eq!(oids, [OTHER.to_string()]);
    // A 1:1 chat names its people in its id: no request.
    let before = server.requests().len();
    let one = member_mris(&client, &format!("19:{OTHER}_{ME_OID}@unq.gbl.spaces"))
        .await
        .unwrap();
    assert_eq!(one, [format!("8:orgid:{OTHER}")]);
    assert_eq!(server.requests().len(), before);

    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        403,
        json!({ "message": "Forbidden" }),
    );
    let e = member_mris(&client, "19:people-2@thread.v2")
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("HTTP 403"));
}

#[tokio::test]
async fn group_calls_ring_the_chats_members_read_now_when_none_are_kept() {
    let server = MockServer::start();
    let client = server.sign_in();
    let thread = format!("19:call-members-{}@thread.v2", std::process::id());
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/"),
        200,
        json!({ "members": [{ "id": format!("8:orgid:{}", ME_OID.to_uppercase()) },
                            { "id": format!("8:orgid:{OTHER}") }, { "id": "28:bot" }] }),
    );
    let got = call_member_mris(&client, &thread).await.unwrap();
    assert_eq!(got, [format!("8:orgid:{OTHER}")]);
    assert_eq!(server.requests_to(&format!("{CHAT}/v1/threads/")).len(), 1);
    // Read once, they are kept: a second call asks nothing.
    let again = call_member_mris(&client, &thread).await.unwrap();
    assert_eq!(again, got);
    assert_eq!(server.requests_to(&format!("{CHAT}/v1/threads/")).len(), 1);
}

#[tokio::test]
async fn messages_with_files_are_posted_as_teams_posts_them() {
    let server = MockServer::start();
    let client = server.sign_in();
    let prefix = format!("{CHAT}/v1/users/ME/conversations/");
    server.json("POST", &prefix, 201, json!({ "OriginalArrivalTime": 1 }));
    let picture = json!({ "fileName": "p.png",
        "filePreview": { "previewUrl": "https://us-api.asm.skype.com/v1/objects/0-wus-d1-abc/views/imgo" } });
    let plain = json!({ "fileName": "a.txt", "filePreview": { "previewUrl": "" } });
    send_with_files(
        &client,
        "19:send-1@thread.v2",
        "a <b> & 'c'",
        vec![picture.clone(), plain.clone()],
    )
    .await
    .unwrap();
    let sent = server.requests_to(&prefix);
    assert_eq!(
        sent[0].path(),
        "/v1/users/ME/conversations/19%3Asend-1%40thread.v2/messages"
    );
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    let b = sent[0].json();
    assert_eq!(b["content"], "<p>a &lt;b&gt; &amp; &#39;c&#39;</p>");
    assert_eq!(b["messagetype"], "RichText/Html");
    assert_eq!(b["imdisplayname"], "Test User");
    assert_eq!(b["amsreferences"], json!(["0-wus-d1-abc"]));
    assert_eq!(b["properties"]["importance"], "");
    assert_eq!(b["properties"]["mentions"], "[]");
    let files: Value = serde_json::from_str(b["properties"]["files"].as_str().unwrap()).unwrap();
    assert_eq!(files, json!([picture, plain]));
    assert!(
        b["clientmessageid"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .is_ok()
    );

    // Marked urgent, with no text and no pictures.
    send_with_files_marked(
        &client,
        "19:send-1@thread.v2",
        "  ",
        vec![plain.clone()],
        "urgent",
    )
    .await
    .unwrap();
    let b = server.requests_to(&prefix)[1].json();
    assert_eq!(b["content"], "");
    assert_eq!(b["properties"]["importance"], "urgent");
    assert!(b.get("amsreferences").is_none());

    send_html_with_files_as(
        &client,
        "19:send-1@thread.v2",
        "<p>hi <span itemid=\"0\">X</span></p>",
        vec![],
        "high",
        r#"[{"@type":"http://schema.skype.com/Mention","itemid":"0"}]"#,
    )
    .await
    .unwrap();
    let b = server.requests_to(&prefix)[2].json();
    assert_eq!(b["properties"]["importance"], "high");
    assert_eq!(
        b["properties"]["mentions"],
        r#"[{"@type":"http://schema.skype.com/Mention","itemid":"0"}]"#
    );
    assert_eq!(b["properties"]["files"], "[]");

    // A refused post is an error.
    server.json("POST", &prefix, 403, json!({}));
    assert!(
        send_with_files(&client, "19:send-1@thread.v2", "x", vec![])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn downloads_are_saved_under_their_own_name_and_never_overwrite() {
    let dir = scratch("download");
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::bytes(200, "application/octet-stream", b"file body".to_vec())
    });
    let object = "https://contoso.sharepoint.com/sites/T/Shared%20Documents/a.txt";
    let file = FileAttachment {
        name: "a.txt".into(),
        file_type: "txt".into(),
        object_url: object.into(),
        share_url: "https://contoso.sharepoint.com/:t:/s/T/abc".into(),
        item_id: String::new(),
        location: String::new(),
        site_url: String::new(),
        preview_url: String::new(),
        preview_width: 0,
        preview_height: 0,
        preview_local: String::new(),
        share_id: String::new(),
    };
    let first = download(&client, &file, &dir).await.unwrap();
    let second = download(&client, &file, &dir).await.unwrap();
    assert_eq!(first, dir.join("a.txt"));
    assert_eq!(second, dir.join("a (1).txt"));
    assert_eq!(std::fs::read(&first).unwrap(), b"file body");
    assert_eq!(std::fs::read(&second).unwrap(), b"file body");
    let sent = server.requests();
    assert_eq!(
        sent[0].path(),
        format!("/v1.0/shares/u!{}/driveItem/content", b64(object))
    );
    assert_eq!(sent[0].header("authorization"), Some("Bearer test-graph"));

    // Without the file's own address, its sharing link is redeemed.
    let linked = FileAttachment {
        object_url: String::new(),
        ..file.clone()
    };
    download(&client, &linked, &dir).await.unwrap();
    assert_eq!(
        server.requests()[2].path(),
        format!(
            "/v1.0/shares/u!{}/driveItem/content",
            b64("https://contoso.sharepoint.com/:t:/s/T/abc")
        )
    );

    let none = FileAttachment {
        object_url: String::new(),
        share_url: "mailto:x".into(),
        ..file.clone()
    };
    let e = download(&client, &none, &dir).await.unwrap_err();
    assert_eq!(format!("{e:#}"), "No download link for a.txt");

    server.on("GET", &format!("{GRAPH}/shares/u!"), |_| {
        Reply::text(404, "itemNotFound")
    });
    let e = download(&client, &file, &dir).await.unwrap_err();
    assert!(format!("{e:#}").contains("HTTP 404"));
    assert!(dir.join("a (2).txt").exists());
    assert!(!dir.join("a (3).txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn thumbnails_are_graphs_c960x540_or_none() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = "https://contoso.sharepoint.com/sites/T/Shared Documents/a b.docx";
    assert_eq!(thumbnail(&client, "file:///x").await.unwrap(), None);
    assert!(server.requests().is_empty());

    server.on("GET", &format!("{GRAPH}/shares/"), |_| {
        Reply::bytes(200, "image/jpeg", vec![0xff, 0xd8, 1, 2])
    });
    let got = thumbnail(&client, url).await.unwrap();
    assert_eq!(got, Some(vec![0xff, 0xd8, 1, 2]));
    let sent = server.requests();
    assert_eq!(sent[0].path(), format!("/v1.0{}", thumbnail_path(url)));
    // The share token is made from the encoded address.
    assert_eq!(
        thumbnail_path(url),
        format!(
            "/shares/u!{}/driveItem/thumbnails/0/c960x540/content",
            b64("https://contoso.sharepoint.com/sites/T/Shared%20Documents/a%20b.docx")
        )
    );

    server.on("GET", &format!("{GRAPH}/shares/"), |_| {
        Reply::bytes(200, "image/jpeg", Vec::new())
    });
    assert_eq!(thumbnail(&client, url).await.unwrap(), None);
    server.on("GET", &format!("{GRAPH}/shares/"), |_| Reply::status(404));
    assert_eq!(thumbnail(&client, url).await.unwrap(), None);
    server.on("GET", &format!("{GRAPH}/shares/"), |_| Reply::status(500));
    assert!(thumbnail(&client, url).await.is_err());
}

#[test]
fn saved_files_stay_in_their_folder_and_take_free_names() {
    let dir = scratch("save");
    let a = save_unique(&dir, "../../escape.txt", b"1").unwrap();
    assert_eq!(a, dir.join("_.._escape.txt"));
    let b = save_unique(&dir, "../../escape.txt", b"2").unwrap();
    assert_eq!(b, dir.join("_.._escape (1).txt"));
    let c = save_unique(&dir, "../../escape.txt", b"3").unwrap();
    assert_eq!(c, dir.join("_.._escape (2).txt"));
    assert_eq!(std::fs::read(&c).unwrap(), b"3");
    // A name that is no file name at all.
    let d = save_unique(&dir, "..", b"4").unwrap();
    assert_eq!(d, dir.join("file"));
    let e = save_unique(&dir, "", b"5").unwrap();
    assert_eq!(e, dir.join("file (1)"));
    let f = save_unique(&dir, "README", b"6").unwrap();
    let g = save_unique(&dir, "README", b"7").unwrap();
    assert_eq!((f, g), (dir.join("README"), dir.join("README (1)")));
    // A folder that isn't there yet is made.
    let nested = dir.join("x").join("y");
    assert_eq!(
        save_unique(&nested, "n.txt", b"").unwrap(),
        nested.join("n.txt")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_addresses_encode_decoded_sharepoint_paths_only() {
    // A channel upload's decoded path.
    assert_eq!(
        web_address("https://contoso.sharepoint.com/sites/T/Shared Documents/notes#1.txt"),
        "https://contoso.sharepoint.com/sites/T/Shared%20Documents/notes%231.txt"
    );
    // Already encoded, or not https: as it is.
    let encoded = "https://contoso-my.sharepoint.com/personal/x/Documents/a%20b.txt";
    assert_eq!(web_address(encoded), encoded);
    let plain = format!("{}://x/a b", "http");
    assert_eq!(web_address(&plain), plain);
    // A host alone.
    assert_eq!(web_address("https://host#frag"), "https://host#frag/");
    // Bytes beyond ASCII are encoded too.
    assert_eq!(web_address("https://h/ä b"), "https://h/%C3%A4%20b");
}

#[test]
fn file_records_read_every_shape_teams_sends() {
    let got = parse_files(&json!([
        // fileInfo's address, a type from the name, a picture preview with
        // its size as text, a share id and a site from baseUrl.
        { "title": "Picture.PNG",
          "fileInfo": { "fileUrl": "https://contoso.sharepoint.com/sites/T/Shared Documents/Picture.PNG",
                        "shareUrl": "https://contoso.sharepoint.com/:i:/s/T/x", "shareId": "u!abc" },
          "baseUrl": "https://contoso.sharepoint.com/sites/T/",
          "filePreview": { "previewUrl": "https://us-api.asm.skype.com/v1/objects/0-a/views/imgo",
                           "previewWidth": "640", "previewHeight": 480 } },
        // A preview that isn't the media store's is not used.
        { "fileName": "b.jpg", "objectUrl": "https://contoso.sharepoint.com/b.jpg",
          "sharepointIds": { "siteUrl": format!("{}://insecure", "http") },
          "filePreview": { "previewUrl": "https://evil.example/x.png", "previewWidth": 10, "previewHeight": 10 } },
        // A tab link that isn't a deeplink keeps no item id.
        { "fileName": "c.docx", "itemid": "tab::x" },
        "not an object",
    ]));
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].name, "Picture.PNG");
    assert_eq!(got[0].file_type, "png");
    assert_eq!(
        got[0].object_url,
        "https://contoso.sharepoint.com/sites/T/Shared%20Documents/Picture.PNG"
    );
    assert_eq!(got[0].share_id, "u!abc");
    assert_eq!(got[0].site_url, "https://contoso.sharepoint.com/sites/T");
    assert_eq!((got[0].preview_width, got[0].preview_height), (640, 480));
    assert_eq!(got[1].preview_url, "");
    assert_eq!((got[1].preview_width, got[1].preview_height), (0, 0));
    assert_eq!(got[1].site_url, "");
    assert_eq!(got[2].item_id, "");
    assert_eq!(got[2].object_url, "");
    assert!(parse_files(&json!({ "not": "a list" })).is_empty());
}

#[test]
fn share_this_file_records_are_teams() {
    let r = shared_record(
        "Plan.DOCX",
        "{00000000-0000-4000-8000-000000000031}",
        "https://contoso.sharepoint.com/sites/T/Shared%20Documents/Plan.DOCX",
        "https://contoso.sharepoint.com/sites/T/",
        "https://contoso.sharepoint.com/:w:/s/T/x",
        "u!x",
    );
    assert_eq!(r["itemid"], "00000000-0000-4000-8000-000000000031");
    assert_eq!(r["id"], r["itemid"]);
    assert_eq!(r["fileType"], "docx");
    assert_eq!(r["fileInfo"]["itemId"], Value::Null);
    assert_eq!(r["fileInfo"]["shareId"], "u!x");
    assert_eq!(
        r["fileInfo"]["shareUrl"],
        "https://contoso.sharepoint.com/:w:/s/T/x"
    );
    assert_eq!(r["baseUrl"], "https://contoso.sharepoint.com/sites/T/");
    assert_eq!(r["state"], Value::Null);
    assert_eq!(r["isUploadError"], false);
    let back = parse_files(&json!([r]));
    assert_eq!(back[0].name, "Plan.DOCX");
    assert_eq!(
        back[0].share_url,
        "https://contoso.sharepoint.com/:w:/s/T/x"
    );
    assert_eq!(back[0].site_url, "https://contoso.sharepoint.com/sites/T");
}

#[test]
fn message_ids_are_positive_and_differ() {
    let (a, b) = (rand_id(), rand_id());
    assert!(i64::try_from(a).is_ok() && i64::try_from(b).is_ok());
    assert_ne!(a, b);
}
