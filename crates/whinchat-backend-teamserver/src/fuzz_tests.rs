// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hostile-input test of the fuzz target `mm_events`: the seeds of the target and inputs a
//! hostile server or a hostile person could make go through the same entries, and nothing may
//! panic, hang or print a token.

use crate::fuzzing;

fn run(data: &[u8]) {
    fuzzing::events(data);
    if let Ok(text) = std::str::from_utf8(data) {
        fuzzing::text(text);
        fuzzing::server(text);
        fuzzing::stored(text);
    }
}

#[test]
fn every_seed_of_the_target_goes_through() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mm_events");
    let mut n = 0;
    for entry in std::fs::read_dir(&dir).expect("the seed folder of the target") {
        let path = entry.unwrap().path();
        run(&std::fs::read(&path).unwrap());
        n += 1;
    }
    assert!(n >= 10, "{n} seeds");
}

#[test]
fn hostile_frames_and_answers_do_no_harm() {
    let deep = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    let deep_obj = format!("{}{}", r#"{"a":"#.repeat(50_000), "1");
    let big_text = "x".repeat(8 << 20);
    let many_mentions = "@a".repeat(200_000);
    let huge_post = format!(
        r#"{{"event":"posted","data":{{"post":"{{\"id\":\"p\",\"message\":\"{}\"}}"}}}}"#,
        "m".repeat(5 << 20)
    );
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0; 4096],
        vec![0xff, 0xfe, 0xfd, b'{', b'"'],
        deep.into_bytes(),
        deep_obj.into_bytes(),
        big_text.into_bytes(),
        many_mentions.into_bytes(),
        huge_post.into_bytes(),
        br#"{"event":"posted","data":{"post":"{\"id\":\"p\",\"create_at\":1e999,\"delete_at\":-9223372036854775808}"}}"#.to_vec(),
        br#"{"event":"posted","data":{"post":{"id":"p","create_at":9223372036854775807,"update_at":-1,"metadata":{"files":[{"size":-5,"mime_type":"\u0000"}],"reactions":[{"emoji_name":"\ud800"}]}}}}"#.to_vec(),
        br#"{"event":"typing","data":{"user_id":"\u0000\n"},"broadcast":{"channel_id":"../../etc"}}"#.to_vec(),
        br#"[{"id":"x","type":null,"name":"__","display_name":null,"total_msg_count":-1}]"#.to_vec(),
        br#"{"order":["a","a","b"],"posts":{"a":{"id":"a","create_at":1},"b":null}}"#.to_vec(),
        "@\u{202e}bob @\u{0} @@@ a@b.c @bob.".as_bytes().to_vec(),
        "emoji :+1::-1::: \u{1f44d}\u{1f3fb}\u{200d}\u{fe0f}".as_bytes().to_vec(),
        "http://[::1]:99999 https://user:pw@host/ http:// ://x \u{0}".as_bytes().to_vec(),
        br#"{"token":"placeholder-token-value","server":"x","user_id":"u","username":"n","display_name":"d"}"#.to_vec(),
    ];
    for c in &cases {
        run(c);
    }
}

#[test]
fn a_stored_sign_in_never_prints_its_token() {
    let token = "TOKEN-that-must-stay-secret-0123";
    let json = format!(
        r#"{{"server":"https://chat.example.invalid","user_id":"u","username":"n","display_name":"d","token":"{token}"}}"#
    );
    let s: crate::secret::Stored = serde_json::from_str(&json).unwrap();
    assert!(!format!("{s:?}").contains(token));
    fuzzing::stored(&json);
}
