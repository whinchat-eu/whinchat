// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The token clients' redirect policy on real redirects (the local test
//! server): followed within Microsoft's services, stopped where the
//! request's token may not go, and given up after ten.

use super::*;
use crate::test_support::{MockServer, Reply};

#[tokio::test]
async fn redirects_go_only_where_the_token_may() {
    let server = MockServer::start();
    let to = |url: &'static str| {
        move |_: &crate::test_support::Request| Reply::status(302).header("location", url)
    };
    server.on(
        "GET",
        "https://teams.microsoft.com/api/away",
        to("https://evil.example/steal"),
    );
    server.on(
        "GET",
        "https://teams.microsoft.com/api/tenant",
        to("https://attacker.sharepoint.com/steal"),
    );
    server.on(
        "GET",
        "https://teams.microsoft.com/api/chatsvc",
        to("https://emea.ng.msg.teams.microsoft.com/landed"),
    );
    server.on(
        "GET",
        "https://teams.microsoft.com/api/plain",
        to("http://teams.microsoft.com/api/landed"),
    );
    server.on(
        "GET",
        "https://teams.microsoft.com/api/loop",
        to("https://teams.microsoft.com/api/loop"),
    );
    server.on(
        "GET",
        "https://emea.ng.msg.teams.microsoft.com/landed",
        |_| Reply::text(200, "landed"),
    );

    let http = http_client();
    // To a host the token may not reach: stopped, the redirect itself is
    // the answer.
    let r = http
        .get("https://teams.microsoft.com/api/away")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    // Nor to a SharePoint site: any tenant's would do, and the Skype
    // token's headers survive a change of host.
    let r = http
        .get("https://teams.microsoft.com/api/tenant")
        .header("X-Skypetoken", "dummy")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    // Never to plain http either.
    let r = http
        .get("https://teams.microsoft.com/api/plain")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    // Another of Teams' hosts: followed (a Teams chain may move to a host
    // that may have its token).
    let r = http
        .get("https://teams.microsoft.com/api/chatsvc")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.text().await.unwrap(), "landed");
    assert!(
        server
            .requests()
            .iter()
            .all(|q| !q.url.starts_with("https://evil.example")
                && !q.url.starts_with("https://attacker.sharepoint.com")
                && !q.url.starts_with("http://"))
    );
    // A loop is given up after ten.
    let e = http
        .get("https://teams.microsoft.com/api/loop")
        .send()
        .await
        .unwrap_err();
    assert!(e.is_redirect(), "{e:?}");
    let tries = server
        .requests_to("https://teams.microsoft.com/api/loop")
        .len();
    assert!((10..=11).contains(&tries), "{tries}");
}
