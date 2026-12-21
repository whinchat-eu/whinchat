// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A message's GIFs and stickers kept on disk: fetched once from Giphy or
//! Teams' sticker host (here the test server, which answers the picture
//! client too), counted while on screen, and gone with the account at
//! sign-out.

use super::*;
use crate::test_support::{MockServer, Reply};

/// A fresh folder under the system's temporary one, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "ost-fun-media-{}-{}",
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

#[test]
fn gifs_on_screen_are_counted_and_the_folder_goes_at_sign_out() {
    let url = format!(
        "https://media1.giphy.com/media/{}/giphy.gif",
        uuid::Uuid::new_v4()
    );
    // Shown in two places: still pinned after one goes.
    pin_fun_media(&url, true);
    pin_fun_media(&url, true);
    pin_fun_media(&url, false);
    assert!(pinned_fun_media().contains(&url));
    pin_fun_media(&url, false);
    assert!(!pinned_fun_media().contains(&url));
    // Unpinning what isn't pinned is fine.
    pin_fun_media(&url, false);
    // Signing out takes the profile's folder with it; again is fine.
    let dir = TempDir::new();
    let folder = dir.0.join(fun_media_folder());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.gif"), b"GIF89a").unwrap();
    forget_fun_media(&dir.0);
    assert!(!folder.exists());
    forget_fun_media(&dir.0);
}

#[tokio::test]
async fn only_giphy_and_teams_sticker_addresses_are_fetched() {
    let dir = TempDir::new();
    for url in [
        "https://example.com/a.gif",
        "http://media.giphy.com/a.gif",
        "https://user@media.giphy.com/a.gif",
        "https://media.giphy.com:8443/a.gif",
        "not a url",
    ] {
        let e = fun_media_file(url, &dir.0).await.unwrap_err();
        assert!(e.to_string().contains("Not a GIF or sticker"), "{url}: {e}");
    }
}

#[tokio::test]
async fn a_gif_is_fetched_once_without_credentials_and_kept() {
    let server = MockServer::start();
    let _client = server.sign_in();
    let dir = TempDir::new();
    let gif = b"GIF89a\x01\x00\x01\x00body".to_vec();
    let url = format!(
        "https://media1.giphy.com/media/{}/giphy.gif",
        uuid::Uuid::new_v4()
    );
    server.on("GET", "https://media1.giphy.com/media/", move |_| {
        Reply::bytes(200, "image/gif", gif.clone())
    });
    let path = fun_media_file(&url, &dir.0).await.unwrap();
    assert_eq!(path.extension().unwrap(), "gif");
    assert!(path.starts_with(dir.0.join(fun_media_folder())));
    assert_eq!(std::fs::read(&path).unwrap(), b"GIF89a\x01\x00\x01\x00body");
    // No credentials go to Giphy.
    let sent = server.requests_to("https://media1.giphy.com/");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("authorization"), None);
    // Kept: shown again without another request.
    assert_eq!(fun_media_file(&url, &dir.0).await.unwrap(), path);
    assert_eq!(server.requests_to("https://media1.giphy.com/").len(), 1);
    // Something that isn't a picture isn't kept.
    let other = format!(
        "https://media1.giphy.com/media/{}/x.gif",
        uuid::Uuid::new_v4()
    );
    server.on("GET", &other, |_| {
        Reply::bytes(200, "text/html", b"<html>".to_vec())
    });
    assert!(fun_media_file(&other, &dir.0).await.is_err());
}

#[tokio::test]
async fn a_switched_off_gif_service_is_not_asked_even_over_a_kept_connection() {
    let server = MockServer::start();
    let instance = crate::instance::Instance::new(Some("gifs-off")).unwrap();
    instance.run(|| server.sign_in());
    let dir = TempDir::new();
    let url = format!(
        "https://media1.giphy.com/media/{}/giphy.gif",
        uuid::Uuid::new_v4()
    );
    server.on("GET", "https://media1.giphy.com/", |_| {
        Reply::bytes(200, "image/gif", b"GIF89a\x01\x00\x01\x00body".to_vec())
    });
    crate::instance::scope(instance, async {
        crate::security::Guard::current().set_privacy(whinchat_protocol::PrivacySettings {
            disabled_features: ["gifs".to_string()].into(),
            ..Default::default()
        });
        let e = fun_media_file(&url, &dir.0).await.unwrap_err();
        assert!(e.to_string().contains("switched off"), "{e}");
    })
    .await;
    assert!(server.requests_to("https://media1.giphy.com/").is_empty());
}
