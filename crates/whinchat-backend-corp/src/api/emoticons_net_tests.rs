// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Emoticons against the local test servers: the roamed reaction
//! settings, the catalogue's cache and the pictures kept on disk.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const PROPS: &str = "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/properties";

/// A fresh folder under the system's temporary one, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ost-0531-emoticons-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn reaction_settings_roam_as_user_properties() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("PUT", PROPS, |_| Reply::status(200));

    set_recent_reactions(&client, &["fire".to_string(), "like".to_string()])
        .await
        .unwrap();
    set_default_reactions(
        &client,
        &["like".to_string(), "yes".to_string(), "heart".to_string()],
    )
    .await
    .unwrap();
    set_skin_tone(&client, 9).await.unwrap();

    let sent = server.requests_to(PROPS);
    assert_eq!(sent.len(), 3);
    assert!(
        sent.iter()
            .all(|r| r.method == "PUT"
                && r.header("authentication") == Some("skypetoken=test-skype"))
    );
    assert_eq!(sent[0].query("name").as_deref(), Some("recentReactions"));
    assert_eq!(
        sent[0].json(),
        json!({"recentReactions": "[\"fire\",\"like\"]"})
    );
    // The client's ids go as the service's keys.
    assert_eq!(
        sent[1].query("name").as_deref(),
        Some("defaultMessageReactions")
    );
    assert_eq!(
        sent[1].json(),
        json!({"defaultMessageReactions": "[\"likeWithFaceMSER\",\"like\",\"heart\"]"})
    );
    // A tone past the last is the last, sent as text.
    assert_eq!(
        sent[2].query("name").as_deref(),
        Some("preferredSkinToneIndex")
    );
    assert_eq!(sent[2].json(), json!({"preferredSkinToneIndex": "5"}));

    server.on("PUT", PROPS, |_| Reply::status(500));
    assert!(set_skin_tone(&client, 1).await.is_err());
    assert!(set_recent_reactions(&client, &[]).await.is_err());
    assert!(set_default_reactions(&client, &[]).await.is_err());
}

#[tokio::test]
async fn reaction_prefs_come_from_the_properties_or_teams_defaults() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        PROPS,
        200,
        json!({
            "recentReactions": "[\"fire\",\"cool\"]",
            "defaultMessageReactions": "[\"like\",\"likeWithFaceMSER\",\"starMSER\"]",
            "preferredSkinToneIndex": 3
        }),
    );
    let p = reaction_prefs(&client).await;
    assert_eq!(p.recent, ["fire", "cool"]);
    assert_eq!(p.tone, 3);
    // Like takes the tone; the service keys become the client's ids.
    assert_eq!(p.quick, ["yes-tone3", "like", "star"]);
    let sent = server.requests_to(PROPS);
    assert_eq!(sent[0].method, "GET");
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );

    // Unreadable: Teams' defaults.
    server.json("GET", PROPS, 500, json!({}));
    let p = reaction_prefs(&client).await;
    assert_eq!(p.tone, 0);
    assert_eq!(p.recent.len(), DEFAULT_RECENT_REACTIONS.len());
    assert_eq!(p.quick, ["yes", "heart", "laugh", "surprised"]);

    // Empty lists and an impossible tone count as unset.
    let p = ReactionPrefs::from_properties(&json!({
        "recentReactions": "[]", "defaultMessageReactions": "not json",
        "preferredSkinToneIndex": "7"
    }));
    assert_eq!(
        (p.recent.len(), p.tone),
        (DEFAULT_RECENT_REACTIONS.len(), 0)
    );
}

#[test]
fn names_characters_and_sizes_are_teams() {
    let c = Catalog::from_json(
        br#"{"categories":[{"id":"c","title":"T","emoticons":[
            {"id":"heart","description":"Heart","unicode":"<3"},
            {"id":"cool","description":"Cool","unicode":"B)","diverse":false},
            {"id":"wave","description":"Wave","unicode":"o/","diverse":true}]}]}"#,
    )
    .unwrap();
    assert_eq!(c.categories[0].emoticons.len(), 3);
    assert_eq!(c.unicode("heart"), "<3");
    assert_eq!(c.unicode("wave-tone2"), "o/");
    assert_eq!(c.unicode("missing"), "");
    for (key, name) in [
        ("yes", "Like"),
        ("heart", "Heart"),
        ("laugh", "Laugh"),
        ("surprised", "Surprised"),
        ("sad", "Sad"),
        ("angry", "Angry"),
        ("cool", "Cool"),
        ("unknownthing", "unknownthing"),
    ] {
        assert_eq!(c.reaction_name(key), name, "{key}");
    }
    // No etag: no version query.
    assert_eq!(
        c.image_url("cool", 20, false).unwrap(),
        format!("{STATICS}{ASSET_PATH}/cool/default/20_f.png")
    );
    assert_eq!(with_tone(Some(&c), "cool", 2), "cool");
    assert_eq!(with_tone(Some(&c), "wave", 9), "wave-tone5");
    assert_eq!(with_tone(None, "wave", 2), "wave");
    assert_eq!(quick_with_tone(&["like".to_string()], 0), ["yes"]);
    assert!(Catalog::from_json(b"{}").is_err());
    // A long key, or one with spaces, has no tone.
    assert_eq!(parse_key("a b-tone2"), ("a b-tone2".into(), 0));
    assert_eq!(parse_key("-tone2"), ("-tone2".into(), 0));
    assert_eq!(parse_key(&"x".repeat(41)).1, 0);
    assert_eq!(server_key("star"), "starMSER");
    assert_eq!(client_key("starMSER"), "star");
    assert_eq!(client_key("likeWithFaceMSER"), "like");
    for (named, hidpi, size) in [
        ("extra-large", false, 100),
        ("large", false, 50),
        ("large", true, 100),
        ("medium-large", false, 40),
        ("medium-large", true, 100),
        ("extra-small", false, 16),
        ("extra-small", true, 20),
        ("small", true, 50),
    ] {
        assert_eq!(asset_size(named, hidpi), size, "{named} {hidpi}");
    }
}

#[test]
fn refused_pictures_are_described_without_their_bytes() {
    assert_eq!(picture_ext(b"BM\0\0", false).unwrap(), "bmp");
    let why = |b: &[u8]| picture_ext(b, false).unwrap_err().to_string();
    assert!(why(b"").contains("(empty)"));
    assert!(why(b"<svg/>").contains("(SVG)"));
    assert!(why(b"  <html>").contains("(markup)"));
    assert!(why(b"\0\0\0\x18ftypavif....").contains("(ISO media (AVIF/HEIC))"));
    assert!(why(b"\x01\x02\x03").contains("(unknown)"));
    assert!(!microsoft_static("not a url"));
    assert!(!microsoft_static("https://127.0.0.1/x.svg"));
}

#[tokio::test]
async fn the_catalogue_is_read_from_its_cache_file() {
    let dir = TempDir::new("catalog");
    let file = dir.0.join(format!("emoticons-{ASSET_VERSION}-en-us.json"));
    std::fs::write(
        &file,
        br#"{"categories":[{"id":"people","title":"People","emoticons":[{"id":"smile","description":"Smile"}]}]}"#,
    )
    .unwrap();
    let c = load_catalog(&dir.0, "en-us").await.unwrap();
    assert_eq!(c.categories[0].title, "People");
    assert_eq!(c.get("smile").unwrap().description, "Smile");
}

#[tokio::test]
async fn emoticon_pictures_are_downloaded_once() {
    use crate::net::mock::serve;
    let dir = TempDir::new("image");
    let base = serve(
        "HTTP/1.1 200 OK\r\ncontent-length: 4",
        vec![b"GIF8".to_vec()],
        std::time::Duration::from_millis(1),
    )
    .await;
    let url = format!("{base}smile/default/30_f.png?v=1");
    // The local server is plain http on loopback, which image_file's own
    // fetch refuses: the download goes through the plain helper.
    let http = reqwest::Client::new();
    let max = REMOTE_IMAGE_MAX_BYTES;
    let path = image_file_with(&url, &dir.0, fetch_capped(&http, &url, max))
        .await
        .unwrap();
    assert!(path.starts_with(dir.0.join("emoticons")));
    // Anything but a name character becomes "_".
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    assert!(name.ends_with("smile_default_30_f.png_v_1"), "{name}");
    assert_eq!(std::fs::read(&path).unwrap(), b"GIF8");
    // Kept: the next call doesn't download it again.
    std::fs::write(&path, b"kept").unwrap();
    assert_eq!(image_file(&url, &dir.0).await.unwrap(), path);
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");

    // Addresses that name no file are refused.
    for bad in [format!("{STATICS}{ASSET_PATH}/"), "...".to_string()] {
        let e = image_file(&bad, &dir.0).await.unwrap_err();
        assert!(e.to_string().contains("Not an emoticon address"), "{e}");
    }

    // A server that refuses is an error, and nothing is kept.
    let refused = serve(
        "HTTP/1.1 404 Not Found\r\ncontent-length: 0",
        vec![],
        std::time::Duration::from_millis(1),
    )
    .await;
    let gone = format!("{refused}gone.png");
    assert!(
        image_file_with(&gone, &dir.0, fetch_capped(&http, &gone, max))
            .await
            .is_err()
    );
    // And image_file itself never fetches from loopback.
    assert!(
        image_file(&format!("{base}other.png"), &dir.0)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn card_pictures_from_teams_go_with_the_skype_token_and_are_kept() {
    let server = MockServer::start();
    let client = server.sign_in();
    let dir = TempDir::new("card");
    let png = b"\x89PNG\r\n\x1a\nbody".to_vec();
    let proxy = "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=https%3A%2F%2Fexample.com%2Fa.png";
    server.on(
        "GET",
        "https://us-prod.asyncgw.teams.microsoft.com/urlp/",
        move |_| Reply::bytes(200, "image/png", png.clone()),
    );
    // Teams' own services need you signed in.
    let e = remote_image_file(proxy, &dir.0, None, false)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Not signed in"), "{e}");
    assert!(server.requests().is_empty());

    let path = remote_image_file(proxy, &dir.0, Some(&client), false)
        .await
        .unwrap();
    assert_eq!(path.extension().unwrap(), "png");
    assert!(path.starts_with(dir.0.join("card-images")));
    assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG\r\n\x1a\nbody");
    // Kept as the app's private data: the file 0600, its folder 0700.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].header("authorization"),
        Some("skype_token test-skype")
    );
    // Kept: asked once.
    assert_eq!(
        remote_image_file(proxy, &dir.0, Some(&client), false)
            .await
            .unwrap(),
        path
    );
    assert_eq!(server.requests().len(), 1);

    // An SVG relayed by the proxy is refused unless the caller allows one.
    let svg_url = "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=b.svg";
    server.on(
        "GET",
        "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=b.svg",
        |_| Reply::bytes(200, "image/svg+xml", b"<svg xmlns='x'/>".to_vec()),
    );
    let e = remote_image_file(svg_url, &dir.0, Some(&client), false)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("SVG"), "{e:#}");
    assert!(format!("{e:#}").contains("us-prod.asyncgw.teams.microsoft.com"));
    let svg = remote_image_file(svg_url, &dir.0, Some(&client), true)
        .await
        .unwrap();
    assert_eq!(svg.extension().unwrap(), "svg");

    // The service's refusal is the error.
    server.on(
        "GET",
        "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=gone",
        |_| Reply::status(404),
    );
    assert!(
        remote_image_file(
            "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=gone",
            &dir.0,
            Some(&client),
            false
        )
        .await
        .is_err()
    );
}
