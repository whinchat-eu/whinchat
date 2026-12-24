//! Message functions in the hub: quotes and mentions, editing, deleting, reactions,
//! people search, files in both directions, previews and drafts. Fake backends only;
//! every file goes to a temporary folder.

use super::*;
use crate::core::MessageCommand;
use crate::core::cache::MemoryKeyStore;
use crate::core::decode::Passthrough;
use whinchat_protocol::{Attachment, AttachmentId, AttachmentKind, ReplyRef};

const ACCT: &str = "corp:p1";

fn caps() -> Capabilities {
    Capabilities {
        replies: true,
        mentions: true,
        people_search: true,
        edit_messages: true,
        delete_messages: true,
        max_attachment_bytes: 8 * 1024 * 1024,
        ..all_caps()
    }
}

fn file(id: &str, name: &str, size: u64, thumb: bool) -> Attachment {
    Attachment {
        id: AttachmentId(id.into()),
        name: name.into(),
        mime: "application/octet-stream".into(),
        size: Some(size),
        kind: AttachmentKind::Other,
        thumbnail_available: thumb,
    }
}

fn person(id: &str, name: &str) -> Person {
    Person {
        id: AccountId(id.into()),
        display_name: name.into(),
        detail: None,
    }
}

/// A factory whose conversation c1 holds an own message, a foreign one and one with files.
fn factory_with(c: Capabilities) -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1"]);
    *f.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        *f.caps.lock().unwrap() = c;
        let mut with_files = msg("c1", "m3", "files", false, 30);
        with_files.attachment_info = vec![
            file("a1", "../../evil name.bin", 100_000, false),
            file("a2", "pic.png", 2_000, true),
        ];
        with_files.attachments = vec!["../../evil name.bin".into(), "pic.png".into()];
        f.history
            .lock()
            .unwrap()
            .get_mut("c1")
            .unwrap()
            .push(with_files);
        f.files
            .lock()
            .unwrap()
            .insert("a1".into(), vec![9; 100_000]);
        f.files
            .lock()
            .unwrap()
            .insert("a2".into(), b"PNGDATA".to_vec());
        *f.people.lock().unwrap() = vec![person("u1", "Demo Bravo"), person("u2", "Demo Brenda")];
    }));
    f
}

async fn open(h: &Harness) -> Arc<Fake> {
    h.ready(&["p1"]).await;
    let f = h.factory.fake("p1");
    h.select(ACCT, "c1");
    until_ok("history", || h.core.message_rows().len() == 3).await;
    f
}

fn cmd_send(text: &str, reply: &str, picked: &str) -> Command {
    Command::Message(MessageCommand::Send {
        account: ACCT.into(),
        conversation: "c1".into(),
        text: text.into(),
        reply_to: reply.into(),
        picked_json: picked.into(),
    })
}

fn row(h: &Harness, id: &str) -> Option<crate::core::rows::MsgRow> {
    h.core.message_rows().into_iter().find(|m| m.id == id)
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap()
}

#[tokio::test]
async fn a_quote_and_mentions_reach_the_backend_with_character_ranges() {
    let h = start("msg-send", &factory_with(caps()));
    let f = open(&h).await;
    h.send(cmd_send(
        "  Hi @Demo Bravo, öl",
        "m1",
        r#"[{"label":"@Demo Bravo","id":"u1"}]"#,
    ));
    until_ok("call", || {
        f.calls()
            .iter()
            .any(|c| c.starts_with("send_with c1 reply=m1 mentions=3+11=u1 "))
    })
    .await;
    // The row carries the quote of the message it answers.
    until_ok("confirmed", || {
        h.core
            .message_rows()
            .last()
            .is_some_and(|m| !m.pending && m.reply_json.contains("m1"))
    })
    .await;
}

#[tokio::test]
async fn what_the_backend_cannot_carry_is_left_out_and_the_text_still_goes() {
    let none = Capabilities {
        replies: false,
        mentions: false,
        ..caps()
    };
    let h = start("msg-nocaps", &factory_with(none));
    let f = open(&h).await;
    h.send(cmd_send(
        "Hi @Demo Bravo",
        "m1",
        r#"[{"label":"@Demo Bravo","id":"u1"}]"#,
    ));
    until_ok("call", || {
        f.calls()
            .iter()
            .any(|c| c == "send_with c1 reply=- mentions= Hi @Demo Bravo")
    })
    .await;
}

fn rich(bold_only: bool) -> Capabilities {
    Capabilities {
        rich_text: if bold_only {
            whinchat_protocol::RichText {
                bold: true,
                ..whinchat_protocol::RichText::default()
            }
        } else {
            whinchat_protocol::RichText::all()
        },
        ..caps()
    }
}

#[tokio::test]
async fn a_backend_with_formatting_gets_the_document_and_the_rest_as_text() {
    let h = start("msg-rich", &factory_with(rich(true)));
    let f = open(&h).await;
    h.send(cmd_send("**bold** and ~~gone~~", "", "[]"));
    until_ok("call", || {
        f.calls()
            .iter()
            .any(|c| c == "send_with c1 reply=- mentions= bold and ~~gone~~")
    })
    .await;
    // The document keeps the formatting the backend shows; the rest is already text in it.
    assert!(
        f.calls()
            .iter()
            .any(|c| c == "format c1 **bold** and \\~\\~gone\\~\\~"),
        "{:?}",
        f.calls()
    );
}

#[tokio::test]
async fn a_backend_without_formatting_gets_the_marks_as_plain_text() {
    let h = start("msg-notrich", &factory_with(caps()));
    let f = open(&h).await;
    h.send(cmd_send("**bold** <u>u</u>", "", "[]"));
    until_ok("call", || {
        f.calls()
            .iter()
            .any(|c| c == "send_with c1 reply=- mentions= **bold** u")
    })
    .await;
    assert!(!f.calls().iter().any(|c| c.starts_with("format ")));
}

#[tokio::test]
async fn an_edit_carries_the_formatting_too() {
    let h = start("msg-rich-edit", &factory_with(rich(false)));
    let f = open(&h).await;
    h.send(Command::Message(MessageCommand::Edit {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m2".into(),
        text: "now **bold**".into(),
        picked_json: "[]".into(),
    }));
    until_ok("edit", || {
        f.calls().iter().any(|c| c == "format c1 m2 now **bold**")
    })
    .await;
    assert!(
        f.calls()
            .iter()
            .any(|c| c.starts_with("edit c1 m2 now bold"))
    );
}

#[tokio::test]
async fn own_messages_can_be_edited_and_deleted_foreign_ones_cannot() {
    let h = start("msg-edit", &factory_with(caps()));
    let f = open(&h).await;
    let edit = |id: &str, text: &str| {
        Command::Message(MessageCommand::Edit {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: id.into(),
            text: text.into(),
            picked_json: "[]".into(),
        })
    };
    h.send(edit("m1", "not mine"));
    h.send(edit("m2", "  better  "));
    until_ok("edited", || {
        row(&h, "m2").is_some_and(|m| m.edited && m.text == "better")
    })
    .await;
    assert!(!f.calls().iter().any(|c| c.starts_with("edit c1 m1")));
    assert_eq!(
        h.core.text_for_edit(ACCT, "c1", "m2"),
        r#"{"picked":[],"text":"better"}"#
    );
    assert_eq!(h.core.text_for_edit(ACCT, "c1", "m1"), "");
    let del = |id: &str| {
        Command::Message(MessageCommand::Delete {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: id.into(),
        })
    };
    h.send(del("m1"));
    h.send(del("m2"));
    until_ok("deleted", || row(&h, "m2").is_none()).await;
    assert!(row(&h, "m1").is_some());
    assert!(!f.calls().iter().any(|c| c == "delete c1 m1"));
}

#[tokio::test]
async fn edit_and_delete_stay_off_when_the_backend_lacks_them() {
    let h = start(
        "msg-nodelete",
        &factory_with(Capabilities {
            edit_messages: false,
            delete_messages: false,
            ..caps()
        }),
    );
    let f = open(&h).await;
    h.send(Command::Message(MessageCommand::Delete {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m2".into(),
    }));
    h.send(Command::Message(MessageCommand::Edit {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m2".into(),
        text: "x".into(),
        picked_json: "[]".into(),
    }));
    h.idle().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !f.calls()
            .iter()
            .any(|c| c.starts_with("delete") || c.starts_with("edit"))
    );
    let caps = json(&h.core.messaging_view().caps_json);
    assert_eq!(caps[ACCT]["edit"], false);
    assert_eq!(caps[ACCT]["delete"], false);
    assert_eq!(caps[ACCT]["replies"], true);
}

#[tokio::test]
async fn reactions_count_up_and_down_and_a_refusal_shows_a_text() {
    let h = start("msg-react", &factory_with(caps()));
    let f = open(&h).await;
    let react = |emoji: &str, add: bool| {
        Command::Message(MessageCommand::React {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: "m1".into(),
            emoji: emoji.into(),
            add,
        })
    };
    h.send(react("👍", true));
    until_ok("added", || {
        row(&h, "m1").is_some_and(|m| m.reactions_json.contains("👍"))
    })
    .await;
    let r = json(&row(&h, "m1").unwrap().reactions_json);
    assert_eq!(
        (r[0]["count"].clone(), r[0]["mine"].clone()),
        (1.into(), true.into())
    );
    h.send(react("👍", false));
    until_ok("removed", || {
        row(&h, "m1").is_some_and(|m| m.reactions_json == "[]")
    })
    .await;
    *f.action_error.lock().unwrap() = Some(ErrorKind::InvalidInput);
    h.send(react("🦄", true));
    until_ok("refused", || {
        h.core.snapshot().error_text.contains("reaction")
    })
    .await;
    assert_eq!(row(&h, "m1").unwrap().reactions_json, "[]");
}

#[tokio::test]
async fn events_change_edits_deletions_and_reactions_in_place() {
    let h = start("msg-events", &factory_with(caps()));
    let f = open(&h).await;
    let mut m = msg("c1", "m1", "changed by the author", false, 10);
    m.edited = true;
    f.emit(Event::MessageEdited(m));
    until_ok("edited", || {
        row(&h, "m1").is_some_and(|m| m.edited && m.text.starts_with("changed"))
    })
    .await;
    f.emit(Event::ReactionsChanged {
        conversation: ConversationId("c1".into()),
        message: MessageId("m1".into()),
        reactions: vec![Reaction {
            emoji: "❤".into(),
            count: 2,
            mine: false,
        }],
    });
    until_ok("reactions", || {
        row(&h, "m1").is_some_and(|m| m.reactions_json.contains("❤"))
    })
    .await;
    f.emit(Event::MessageDeleted {
        conversation: ConversationId("c1".into()),
        message: MessageId("m1".into()),
    });
    until_ok("deleted", || row(&h, "m1").is_none()).await;
}

#[tokio::test]
async fn people_search_keeps_only_the_newest_answer() {
    let h = start("msg-people", &factory_with(caps()));
    let f = open(&h).await;
    let (tx, rx) = oneshot::channel();
    *f.people_gate.lock().unwrap() = Some(rx);
    let search = |q: &str| {
        Command::Message(MessageCommand::SearchPeople {
            account: ACCT.into(),
            query: q.into(),
        })
    };
    h.send(search("Dem"));
    until_ok("first call", || f.calls().iter().any(|c| c == "people Dem")).await;
    h.send(search("Brend"));
    until_ok("people", || {
        h.core.messaging_view().people_json.contains("Brenda")
    })
    .await;
    // The slow first answer arrives late and is dropped.
    tx.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let v = h.core.messaging_view();
    assert_eq!(v.people_query, "Brend");
    assert!(!v.people_json.contains("Bravo"));
    h.send(Command::Message(MessageCommand::ClearPeople));
    until_ok("cleared", || h.core.messaging_view().people_json == "[]").await;
}

fn with_staging(
    keys: Option<&Arc<MemoryKeyStore>>,
) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let keys = keys.cloned();
    move |cfg, dir| {
        let staging = dir.join("staging");
        cfg.staging = Some(Arc::new(move |_, _| Some(staging.clone())));
        cfg.decoder = Some(Arc::new(Passthrough));
        cfg.paths.drafts = Some(dir.join("drafts.bin"));
        if let Some(k) = keys {
            cfg.key_store = Some(k.clone());
        }
    }
}

fn write(dir: &std::path::Path, name: &str, size: usize) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, vec![7u8; size]).unwrap();
    p
}

fn send_file(p: &std::path::Path) -> Command {
    Command::Message(MessageCommand::SendFile {
        account: ACCT.into(),
        conversation: "c1".into(),
        path: p.to_string_lossy().into_owned(),
    })
}

fn transfer_states(h: &Harness) -> Vec<String> {
    json(&h.core.messaging_view().transfers_json)
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_small_file_goes_inline_and_a_big_one_through_the_staging_folder() {
    let h = start_with("msg-upload", &factory_with(caps()), with_staging(None));
    let f = open(&h).await;
    let small = write(&h.dir, "small.txt", 1000);
    let big = write(&h.dir, "big.bin", 2 * 1024 * 1024);
    h.send(send_file(&small));
    h.send(send_file(&big));
    until_ok("both sent", || {
        f.uploads.lock().unwrap().len() == 2 && transfer_states(&h) == ["done", "done"]
    })
    .await;
    let up = f.uploads.lock().unwrap().clone();
    assert!(up.contains(&("small.txt".to_string(), 1000, true)));
    assert!(up.contains(&("big.bin".to_string(), 2 * 1024 * 1024, false)));
    // The staged copy is gone again, the original is untouched.
    let left = std::fs::read_dir(h.dir.join("staging")).map_or(0, Iterator::count);
    assert_eq!(left, 0);
    assert!(big.exists());
}

#[tokio::test]
async fn a_file_above_the_limit_is_refused_before_anything_is_read() {
    let h = start_with(
        "msg-toobig",
        &factory_with(Capabilities {
            max_attachment_bytes: 1500,
            ..caps()
        }),
        with_staging(None),
    );
    let f = open(&h).await;
    h.send(send_file(&write(&h.dir, "a.bin", 4000)));
    until_ok("failed", || transfer_states(&h) == ["failed"]).await;
    let t = json(&h.core.messaging_view().transfers_json);
    assert!(t[0]["error"].as_str().unwrap().contains("limit"), "{t}");
    assert!(f.uploads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_big_file_without_a_staging_folder_fails_with_a_text_and_nothing_goes_out() {
    let h = start("msg-nostaging", &factory_with(caps()));
    let f = open(&h).await;
    h.send(send_file(&write(&h.dir, "big.bin", 2 * 1024 * 1024)));
    until_ok("failed", || transfer_states(&h) == ["failed"]).await;
    assert!(f.uploads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn files_stay_off_when_the_backend_has_no_attachments() {
    let h = start_with(
        "msg-nofiles",
        &factory_with(Capabilities {
            attachments: false,
            max_attachment_bytes: 0,
            ..caps()
        }),
        with_staging(None),
    );
    let f = open(&h).await;
    h.send(send_file(&write(&h.dir, "a.txt", 10)));
    until_ok("failed", || transfer_states(&h) == ["failed"]).await;
    assert!(f.uploads.lock().unwrap().is_empty());
}

fn download(att: &str, target: &std::path::Path) -> Command {
    Command::Message(MessageCommand::Download {
        account: ACCT.into(),
        conversation: "c1".into(),
        message: "m3".into(),
        attachment: att.into(),
        target: target.to_string_lossy().into_owned(),
    })
}

#[tokio::test]
async fn a_download_happens_only_on_command_and_saves_under_a_safe_name() {
    let h = start_with("msg-download", &factory_with(caps()), with_staging(None));
    let f = open(&h).await;
    // Showing the message fetched nothing.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!f.calls().iter().any(|c| c.starts_with("fetch")));
    let out = h.dir.join("saved");
    std::fs::create_dir_all(&out).unwrap();
    // The place the person chose has a hostile name; the file lands inside the folder.
    h.send(download("a1", &out.join("../escape.bin")));
    until_ok("done", || transfer_states(&h) == ["done"]).await;
    let t = json(&h.core.messaging_view().transfers_json);
    let path = PathBuf::from(t[0]["path"].as_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), vec![9u8; 100_000]);
    assert!(!path.to_string_lossy().contains(".part"));
    assert_eq!(t[0]["done"], 100_000);
}

#[tokio::test]
async fn a_download_to_a_folder_takes_a_free_clean_name() {
    let h = start_with("msg-folder", &factory_with(caps()), with_staging(None));
    let _f = open(&h).await;
    let out = h.dir.join("saved");
    std::fs::create_dir_all(&out).unwrap();
    h.send(download("a1", &out));
    until_ok("first", || transfer_states(&h) == ["done"]).await;
    h.send(download("a1", &out));
    until_ok("second", || transfer_states(&h) == ["done", "done"]).await;
    let names: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names
            .iter()
            .all(|n| !n.contains('/') && !n.starts_with('.')),
        "{names:?}"
    );
}

#[tokio::test]
async fn a_download_can_be_cancelled_and_leaves_no_partial_file() {
    let h = start_with("msg-cancel", &factory_with(caps()), with_staging(None));
    let f = open(&h).await;
    *f.chunk_wait.lock().unwrap() = Duration::from_millis(150);
    let out = h.dir.join("saved");
    std::fs::create_dir_all(&out).unwrap();
    h.send(download("a1", &out.join("x.bin")));
    until_ok("running", || transfer_states(&h) == ["running"]).await;
    let id = json(&h.core.messaging_view().transfers_json)[0]["id"]
        .as_u64()
        .unwrap();
    h.send(Command::Message(MessageCommand::CancelTransfer(id)));
    until_ok("cancelled", || transfer_states(&h) == ["cancelled"]).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    h.send(Command::Message(MessageCommand::DismissTransfer(id)));
    until_ok("dismissed", || transfer_states(&h).is_empty()).await;
}

#[tokio::test]
async fn a_download_above_the_limit_or_without_a_known_attachment_does_nothing_risky() {
    let h = start_with(
        "msg-dlimit",
        &factory_with(Capabilities {
            max_attachment_bytes: 50_000,
            ..caps()
        }),
        with_staging(None),
    );
    let f = open(&h).await;
    h.send(download("a1", &h.dir.join("x.bin")));
    until_ok("failed", || transfer_states(&h) == ["failed"]).await;
    h.send(download("nope", &h.dir.join("y.bin")));
    h.idle().await;
    assert!(!f.calls().iter().any(|c| c.starts_with("fetch")));
    assert_eq!(transfer_states(&h), ["failed"]);
}

#[tokio::test]
async fn a_preview_is_fetched_decoded_and_handed_over_as_a_data_address() {
    let h = start_with("msg-thumb", &factory_with(caps()), with_staging(None));
    let f = open(&h).await;
    let ask = |att: &str| {
        Command::Message(MessageCommand::Thumbnail {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: "m3".into(),
            attachment: att.into(),
        })
    };
    // a1 has no preview: nothing is fetched.
    h.send(ask("a1"));
    h.send(ask("a2"));
    h.send(ask("a2"));
    until_ok("ready", || h.core.messaging_view().thumbs_revision > 0).await;
    let key = crate::core::state::file_key(ACCT, "c1", "m3", "a2");
    let url = h.core.thumbnail_url(&key);
    assert!(url.starts_with("data:image/png;base64,"));
    assert_eq!(
        f.calls()
            .iter()
            .filter(|c| c.starts_with("thumbnail"))
            .count(),
        1
    );
    assert_eq!(h.core.thumbnail_url("other"), "");
}

#[tokio::test]
async fn drafts_survive_a_restart_encrypted_and_per_conversation() {
    let keys = Arc::new(MemoryKeyStore::default());
    let h = start_with(
        "msg-drafts",
        &factory_with(caps()),
        with_staging(Some(&keys)),
    );
    let _f = open(&h).await;
    let save = |conv: &str, text: &str| {
        Command::Message(MessageCommand::SaveDraft {
            account: ACCT.into(),
            conversation: conv.into(),
            text: text.into(),
            picked_json: r#"[{"label":"@Demo Bravo","id":"u1"}]"#.into(),
            reply_to: "m1".into(),
        })
    };
    h.send(save("c1", "secret words for later"));
    h.send(save("c2", "other one"));
    h.send(Command::Message(MessageCommand::FlushDrafts));
    h.idle().await;
    let path = h.dir.join("drafts.bin");
    until_ok("file", || path.exists()).await;
    let raw = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("secret"));
    assert_eq!(h.core.messaging_view().drafts_status, "stored");
    h.core.shutdown();
    let dir = h.dir.clone();
    drop(h);
    let h2 = start_in(dir, &factory_with(caps()), with_staging(Some(&keys)));
    let d = json(&h2.core.draft_of(ACCT, "c1"));
    assert_eq!(d["text"], "secret words for later");
    assert_eq!(d["replyTo"], "m1");
    assert_eq!(d["picked"][0]["id"], "u1");
    assert_eq!(json(&h2.core.draft_of(ACCT, "c2"))["text"], "other one");
    assert_eq!(h2.core.draft_of(ACCT, "c3"), "");
}

fn save_draft(conv: &str, text: &str) -> Command {
    Command::Message(MessageCommand::SaveDraft {
        account: ACCT.into(),
        conversation: conv.into(),
        text: text.into(),
        picked_json: "[]".into(),
        reply_to: String::new(),
    })
}

#[tokio::test]
async fn the_list_learns_which_conversations_have_a_draft_but_not_the_text() {
    let keys = Arc::new(MemoryKeyStore::default());
    let h = start_with(
        "msg-draft-marks",
        &factory_with(caps()),
        with_staging(Some(&keys)),
    );
    let _f = open(&h).await;
    h.idle().await;
    let marks = |h: &Harness| json(&h.core.messaging_view().draft_keys_json);
    let changes = |h: &Harness| h.changes.load(Ordering::SeqCst);
    assert_eq!(marks(&h), serde_json::json!({}));
    let before = changes(&h);
    h.send(save_draft("c1", "secret words"));
    assert_eq!(marks(&h), serde_json::json!({ format!("{ACCT}|c1"): true }));
    assert!(changes(&h) > before, "a new draft tells the interface");
    assert!(!h.core.messaging_view().draft_keys_json.contains("secret"));
    let before = changes(&h);
    h.send(save_draft("c1", "secret words and more"));
    assert_eq!(changes(&h), before, "typing on in a draft does not");
    h.send(save_draft("c1", "  "));
    assert_eq!(marks(&h), serde_json::json!({}));
    assert!(
        changes(&h) > before,
        "a draft that goes tells the interface"
    );
}

/// No `FlushDrafts`, no shutdown: what a crash leaves behind is what the hub wrote on its own.
#[tokio::test]
async fn a_draft_survives_a_crash_without_a_last_write() {
    let keys = Arc::new(MemoryKeyStore::default());
    let h = start_with(
        "msg-draft-crash",
        &factory_with(caps()),
        with_staging(Some(&keys)),
    );
    let _f = open(&h).await;
    h.send(save_draft("c1", "typed before the crash"));
    let path = h.dir.join("drafts.bin");
    // The hub writes within `DRAFT_FLUSH` (2 s) by itself.
    until_ok("written without a flush", || path.exists()).await;
    let written = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&written).contains("typed"));
    let dir = h.dir.clone();
    drop(h);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        written,
        "nothing was written at the end"
    );
    let h2 = start_in(dir, &factory_with(caps()), with_staging(Some(&keys)));
    assert_eq!(
        json(&h2.core.draft_of(ACCT, "c1"))["text"],
        "typed before the crash"
    );
    assert_eq!(
        json(&h2.core.messaging_view().draft_keys_json),
        serde_json::json!({ format!("{ACCT}|c1"): true })
    );
}

#[tokio::test]
async fn quotes_in_the_history_become_rows() {
    let f = factory_with(caps());
    let prev = Arc::new(Mutex::new(()));
    let _ = prev;
    let h = start("msg-rows", &f);
    let fake = open(&h).await;
    let mut m = msg("c1", "m4", "answer", false, 40);
    m.reply_to = Some(ReplyRef {
        id: MessageId("m1".into()),
        sender_name: Some("Demo Bravo".into()),
        preview: Some("one".into()),
    });
    fake.emit(Event::Message(m));
    until_ok("row", || {
        row(&h, "m4").is_some_and(|r| r.reply_json.contains("Demo Bravo"))
    })
    .await;
    let r = row(&h, "m3").unwrap();
    let a = json(&r.attachments_json);
    assert!(!a[0]["name"].as_str().unwrap().contains('/'));
    assert_eq!(a[1]["thumb"], true);
}

#[tokio::test]
async fn a_poll_a_voice_note_and_a_bare_file_are_not_edited() {
    let factory = factory_with(caps());
    let setup = factory.setup.lock().unwrap().take().unwrap();
    *factory.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        setup(f);
        let mut list = f.history.lock().unwrap();
        let c1 = list.get_mut("c1").unwrap();
        let mut poll = msg("c1", "m5", "", true, 50);
        poll.poll = Some(whinchat_protocol::Poll {
            question: "Lunch?".into(),
            ..Default::default()
        });
        let mut voice = msg("c1", "m6", "", true, 60);
        voice.attachment_info = vec![Attachment {
            kind: AttachmentKind::Audio,
            mime: "audio/ogg".into(),
            ..file("v1", "voice.ogg", 900, false)
        }];
        let mut bare = msg("c1", "m7", "", true, 70);
        bare.attachment_info = vec![file("b1", "report.pdf", 900, false)];
        c1.extend([poll, voice, bare]);
    }));
    let h = start("msg-edit-kinds", &factory);
    h.ready(&["p1"]).await;
    let f = h.factory.fake("p1");
    h.select(ACCT, "c1");
    until_ok("history", || h.core.message_rows().len() == 6).await;
    for id in ["m5", "m6", "m7"] {
        assert_eq!(
            h.core.text_for_edit(ACCT, "c1", id),
            "",
            "{id} has no text to edit"
        );
        let convo = json(&row(&h, id).unwrap().convo_json);
        assert_eq!(convo["editable"], false, "{id}");
        h.send(Command::Message(MessageCommand::Edit {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: id.into(),
            text: "x".into(),
            picked_json: "[]".into(),
        }));
    }
    // A text message of ours still is.
    assert!(h.core.text_for_edit(ACCT, "c1", "m2").contains("two"));
    assert_eq!(row(&h, "m2").unwrap().convo_json, "");
    h.idle().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !f.calls().iter().any(|c| c.starts_with("edit")),
        "{:?}",
        f.calls()
    );
}

/// R-01 with the send paths: the key list is gone while the keyring knows it was written, and
/// with it the switch that set a conversation to `OpenPGP`. "Normal sending" there would be plain
/// text in a conversation meant to be encrypted, so nothing goes out (text, composer, edit,
/// thread answer, file) until the person starts with an empty list.
#[tokio::test]
async fn a_lost_key_list_sends_nothing_until_the_person_starts_with_an_empty_one() {
    let keys = Arc::new(MemoryKeyStore::default());
    let dir = temp_dir("msg-pgp-lost");
    let key = crate::core::state::conv_key(ACCT, "c1");
    {
        let h = start_in(
            dir.clone(),
            &factory_with(caps()),
            with_staging(Some(&keys)),
        );
        open(&h).await;
        let pgp = h.core.pgp();
        pgp.set_enabled(true);
        pgp.set_conv(&key, true, &[], None);
        assert!(h.core.pgp_view_json().contains(r#""status":"stored""#));
    }
    std::fs::remove_file(dir.join("pgp-keys.bin")).unwrap();
    let h = start_in(
        dir.clone(),
        &factory_with(caps()),
        with_staging(Some(&keys)),
    );
    let f = open(&h).await;
    assert!(h.core.pgp_view_json().contains(r#""status":"missing""#));
    let upload = write(&h.dir, "note.txt", 10);
    let sends = [
        send_cmd(ACCT, "c1", "secret one"),
        cmd_send("secret two", "", ""),
        cmd_send("secret three", "m2", ""),
        Command::Message(MessageCommand::Edit {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: "m2".into(),
            text: "secret four".into(),
            picked_json: String::new(),
        }),
        Command::Convo(crate::core::ConvoCommand::SendInThread {
            account: ACCT.into(),
            conversation: "c1".into(),
            root: "m2".into(),
            text: "secret five".into(),
            picked_json: String::new(),
        }),
        send_file(&upload),
    ];
    for c in sends {
        h.send(c);
    }
    until_ok("refused", || !h.core.snapshot().error_text.is_empty()).await;
    h.idle().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let leaked: Vec<String> = f
        .calls()
        .into_iter()
        .filter(|c| c.contains("secret") || c.starts_with("upload"))
        .collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    // The person decides: an empty list, no conversation set to OpenPGP, plain text again.
    h.core.pgp().start_empty_list();
    h.send(send_cmd(ACCT, "c1", "after the decision"));
    until_ok("sent", || {
        f.calls()
            .iter()
            .any(|c| c.ends_with("c1 after the decision"))
    })
    .await;
}
