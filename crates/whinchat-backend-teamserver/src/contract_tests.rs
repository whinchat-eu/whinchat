// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shared contract of the backends (`whinchat_protocol::contract`) against the local mock.

use whinchat_protocol::contract::{self, Fixture};
use whinchat_protocol::{AttachmentId, ConversationId, MessageId};

use crate::mock::{Mock, resp};
use crate::tests::{account, id, me, post_json, script, signed_in, town};

#[tokio::test]
async fn the_backend_keeps_the_contract() {
    let m = Mock::http().await;
    script(&m);
    let p1 = id("p1");
    m.on_fn("POST", "/posts", |_| {
        resp(200, &post_json("pnew", &town(), &me(), "x", 5))
    });
    m.on("PUT", &format!("/posts/{p1}/patch"), vec![resp(200, "{}")]);
    m.on("DELETE", &format!("/posts/{p1}"), vec![resp(200, "{}")]);
    m.on("POST", "/channels/members/me/view", vec![resp(200, "{}")]);
    m.on(
        "GET",
        &format!("/channels/{}/posts", town()),
        vec![resp(
            200,
            &format!(
                r#"{{"order":["{p1}"],"posts":{{"{p1}":{}}}}}"#,
                post_json("p1", &town(), &me(), "x", 5)
            ),
        )],
    );
    m.on(
        "POST",
        &format!("/users/me/posts/{p1}/set_unread"),
        vec![resp(200, "{}")],
    );
    let f1 = id("f1");
    m.on(
        "POST",
        "/files",
        vec![resp(
            200,
            &format!(
                r#"{{"file_infos":[{{"id":"{f1}","name":"a.txt","size":5}}],"client_ids":[]}}"#
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/files/{f1}/info"),
        vec![resp(
            200,
            &format!(r#"{{"id":"{f1}","name":"a.txt","size":5,"mime_type":"text/plain"}}"#),
        )],
    );
    m.on(
        "GET",
        &format!("/files/{f1}"),
        vec![
            resp(200, "")
                .bytes(b"hello")
                .header("Content-Type", "text/plain"),
        ],
    );
    let b = signed_in(&m);
    let requests = || m.requests().len();
    contract::all(&Fixture {
        backend: &b,
        account: account(),
        conversation: ConversationId(town()),
        own_message: MessageId(p1.clone()),
        attachment: Some((AttachmentId(f1), b"hello".to_vec())),
        requests: Some(&requests),
    })
    .await;
}
