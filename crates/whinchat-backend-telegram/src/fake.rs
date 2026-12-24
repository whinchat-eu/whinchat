// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A scripted stand-in for TDLib: it answers the requests this backend sends
//! the way TDLib does (answers carry the `@extra` of the request, updates
//! have none), keeps a small world (one account, a few chats and messages)
//! and records every request. Nothing here touches a network or a library.
//! All data is synthetic.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use whinchat_protocol::Result;

use crate::td::{TdClient, TdFactory};

pub const PHONE: &str = "+4915550000001";
pub const CODE: &str = "12345";
pub const PASSWORD: &str = "correct horse";
pub const ME: i64 = 1000;
pub const ALICE: i64 = 2000;
pub const CHAT: i64 = 5000;
pub const SECRET_CHAT: i64 = 5001;
pub const STEP: i64 = 1 << 20;

/// What the fake world does on purpose, set by a test.
#[derive(Default)]
pub struct Knobs {
    /// The account has a two-step password.
    pub two_step: bool,
    /// A phone number that Telegram has no account for.
    pub register: bool,
    /// `getChatHistory` answers with one message first (TDLib while it loads).
    pub short_history: bool,
    /// Sent messages stay pending (no network).
    pub offline: bool,
    /// Sending fails with this TDLib error.
    pub reject_send: Option<(i64, &'static str)>,
    /// `sendMessage` answers with a message that already failed.
    pub failed_at_once: bool,
    /// Any request of this type fails with this error.
    pub fail: HashMap<String, (i64, &'static str)>,
    /// The version `getOption` reports.
    pub version: String,
    /// Requests are not answered (a hung TDLib).
    pub mute: bool,
    /// A finished download is put outside TDLib's files folder.
    pub download_outside: bool,
    /// A finished download has one byte less than the file's size.
    pub short_download: bool,
    /// `loadChats` loads at most this many chats per call, `getChats` lists only those, and
    /// 404 says all are loaded (TDLib against the service); `None`: all at once.
    pub load_step: Option<usize>,
}

pub struct World {
    pub knobs: Knobs,
    pub signed_in: bool,
    pub requests: Vec<Value>,
    pub params_seen: Vec<Value>,
    pub clients: u32,
    chats: Vec<Value>,
    messages: HashMap<i64, Vec<Value>>,
    next_id: i64,
    next_file: i64,
    /// What TDLib knows of files: the remote content and name, by file id.
    files: HashMap<i64, (String, Vec<u8>)>,
    /// Where a downloaded file is, by file id.
    local: HashMap<i64, std::path::PathBuf>,
    /// What was uploaded by `sendMessage`: name and content.
    pub uploads: Vec<(String, Vec<u8>)>,
    out: Option<Sender<String>>,
    /// Updates that follow the answer of the request that caused them.
    late: Vec<Value>,
    /// The chats `loadChats` loaded so far (with `Knobs::load_step`).
    loaded: usize,
}

#[derive(Clone)]
pub struct Fake(pub Arc<Mutex<World>>);

fn user(id: i64, first: &str) -> Value {
    json!({"@type": "user", "id": id, "first_name": first, "last_name": "", "usernames": null})
}

fn text(chat: i64, id: i64, sender: i64, outgoing: bool, body: &str) -> Value {
    json!({"@type": "message", "id": id, "chat_id": chat, "date": 1_700_000_000 + id / STEP,
        "is_outgoing": outgoing,
        "sender_id": {"@type": "messageSenderUser", "user_id": sender},
        "content": {"@type": "messageText", "text": {"@type": "formattedText", "text": body,
            "entities": []}}})
}

/// A `file` object that is not on this machine.
fn remote_file(id: i64, size: usize) -> Value {
    json!({"@type": "file", "id": id, "size": size, "expected_size": size,
        "local": {"@type": "localFile", "path": "", "can_be_downloaded": true,
            "is_downloading_active": false, "is_downloading_completed": false,
            "downloaded_size": 0},
        "remote": {"@type": "remoteFile", "id": format!("remote-{id}"), "is_uploading_active": false,
            "is_uploading_completed": true, "uploaded_size": size}})
}

fn with_message(chat: i64, id: i64, sender: i64, outgoing: bool, content: Value) -> Value {
    let mut m = text(chat, id, sender, outgoing, "");
    m["content"] = content;
    m
}

/// What an incoming file looks like in a message.
pub enum Media {
    Document {
        name: &'static str,
        mime: &'static str,
        bytes: Vec<u8>,
        thumbnail: Option<Vec<u8>>,
    },
    /// A photo with a small and a large size.
    Photo { small: Vec<u8>, large: Vec<u8> },
}

impl Fake {
    pub fn new() -> Self {
        let mut messages = HashMap::new();
        messages.insert(
            CHAT,
            vec![
                text(CHAT, STEP, ALICE, false, "Hello from Alice"),
                text(CHAT, 2 * STEP, ME, true, "Hi Alice"),
                text(CHAT, 3 * STEP, ALICE, false, "How are you?"),
            ],
        );
        messages.insert(
            SECRET_CHAT,
            vec![text(SECRET_CHAT, STEP, ALICE, false, "Psst")],
        );
        let chat = |id: i64, title: &str, t: Value, unread: i64, last: i64| {
            let m = messages[&id].last().cloned().unwrap_or(Value::Null);
            let _ = last;
            json!({"@type": "chat", "id": id, "title": title, "type": t, "unread_count": unread,
                "notification_settings": {"mute_for": 0}, "last_message": m})
        };
        let chats = vec![
            chat(
                CHAT,
                "Alice Example",
                json!({"@type": "chatTypePrivate", "user_id": ALICE}),
                2,
                0,
            ),
            chat(
                SECRET_CHAT,
                "Alice Example",
                json!({"@type": "chatTypeSecret", "user_id": ALICE, "secret_chat_id": 1}),
                0,
                0,
            ),
        ];
        Self(Arc::new(Mutex::new(World {
            knobs: Knobs {
                version: "1.8.50".into(),
                ..Knobs::default()
            },
            signed_in: false,
            requests: Vec::new(),
            params_seen: Vec::new(),
            clients: 0,
            chats,
            messages,
            next_id: 10 * STEP,
            next_file: 100,
            files: HashMap::new(),
            local: HashMap::new(),
            uploads: Vec::new(),
            out: None,
            late: Vec::new(),
            loaded: 0,
        })))
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    /// Adds `n` group chats without messages, titled `Group 0`, `Group 1`, ... (ids from 90000).
    pub fn add_groups(&self, n: usize) {
        let mut w = self.world();
        for i in 0..n {
            let id = 90_000 + i64::try_from(i).unwrap();
            w.chats.push(
                json!({"@type": "chat", "id": id, "title": format!("Group {i}"),
                "type": {"@type": "chatTypeBasicGroup", "basic_group_id": id},
                "unread_count": 0, "notification_settings": {"mute_for": 0}}),
            );
        }
    }

    /// The factory of clients on this world (each call is a new TDLib start;
    /// the database, here `signed_in`, outlives it).
    pub fn factory(&self) -> TdFactory {
        let fake = self.clone();
        Arc::new(move || -> Result<Arc<dyn TdClient>> {
            let (tx, rx) = channel();
            {
                let mut w = fake.world();
                w.out = Some(tx);
                w.clients += 1;
                w.push(&json!({"@type": "updateAuthorizationState",
                    "authorization_state": {"@type": "authorizationStateWaitTdlibParameters"}}));
            }
            Ok(Arc::new(FakeTd {
                fake: fake.clone(),
                rx: Mutex::new(rx),
            }))
        })
    }

    /// An update from outside (another device, the network).
    pub fn push(&self, v: &Value) {
        self.world().push(v);
    }

    /// A message from Alice arrives in the chat.
    pub fn incoming(&self, chat: i64, body: &str) -> Value {
        let mut w = self.world();
        let id = w.fresh_id();
        let m = text(chat, id, ALICE, false, body);
        w.messages.entry(chat).or_default().push(m.clone());
        w.push(&json!({"@type": "updateNewMessage", "message": m}));
        m
    }

    /// A poll from Alice arrives in the chat.
    pub fn incoming_poll(
        &self,
        chat: i64,
        question: &str,
        options: &[&str],
        multiple: bool,
    ) -> Value {
        let mut w = self.world();
        let id = w.fresh_id();
        let poll_id = w.fresh_id();
        let options: Vec<Value> = options
            .iter()
            .map(|o| {
                json!({"@type": "pollOption", "text": {"@type": "formattedText", "text": o,
                "entities": []}, "voter_count": 0, "vote_percentage": 0, "is_chosen": false})
            })
            .collect();
        let m = with_message(
            chat,
            id,
            ALICE,
            false,
            json!({"@type": "messagePoll", "poll": {"@type": "poll", "id": poll_id,
                "question": {"@type": "formattedText", "text": question, "entities": []},
                "options": options, "total_voter_count": 0, "is_anonymous": true,
                "type": {"@type": "pollTypeRegular", "allow_multiple_answers": multiple},
                "is_closed": false}}),
        );
        w.messages.entry(chat).or_default().push(m.clone());
        w.push(&json!({"@type": "updateNewMessage", "message": m}));
        m
    }

    /// A message with a file arrives (the file stays on Telegram's side
    /// until `downloadFile`).
    pub fn incoming_media(&self, chat: i64, media: Media) -> Value {
        let mut w = self.world();
        let id = w.fresh_id();
        let content = w.media_content(media);
        let m = with_message(chat, id, ALICE, false, content);
        w.messages.entry(chat).or_default().push(m.clone());
        w.push(&json!({"@type": "updateNewMessage", "message": m}));
        m
    }

    /// Where TDLib keeps downloaded files, as the backend told it.
    pub fn files_dir(&self) -> Option<std::path::PathBuf> {
        self.world().files_dir()
    }

    /// The requests of one type, in order.
    pub fn requests_of(&self, kind: &str) -> Vec<Value> {
        self.world()
            .requests
            .iter()
            .filter(|r| r["@type"] == kind)
            .cloned()
            .collect()
    }
}

impl World {
    fn fresh_id(&mut self) -> i64 {
        self.next_id += STEP;
        self.next_id
    }

    pub fn push(&self, v: &Value) {
        if let Some(tx) = &self.out {
            let _ = tx.send(v.to_string());
        }
    }

    fn files_dir(&self) -> Option<std::path::PathBuf> {
        self.params_seen
            .last()
            .and_then(|p| p["files_directory"].as_str())
            .map(std::path::PathBuf::from)
    }

    fn new_file(&mut self, name: &str, bytes: Vec<u8>) -> Value {
        self.next_file += 1;
        let id = self.next_file;
        let obj = remote_file(id, bytes.len());
        self.files.insert(id, (name.to_string(), bytes));
        obj
    }

    fn media_content(&mut self, media: Media) -> Value {
        match media {
            Media::Document {
                name,
                mime,
                bytes,
                thumbnail,
            } => {
                let file = self.new_file(name, bytes);
                let thumb = thumbnail.map(|t| {
                    let f = self.new_file("thumb.jpg", t);
                    json!({"@type": "thumbnail", "format": {"@type": "thumbnailFormatJpeg"},
                        "width": 90, "height": 90, "file": f})
                });
                json!({"@type": "messageDocument",
                    "document": {"@type": "document", "file_name": name, "mime_type": mime,
                        "thumbnail": thumb, "document": file},
                    "caption": {"@type": "formattedText", "text": "", "entities": []}})
            }
            Media::Photo { small, large } => {
                let s = self.new_file("small.jpg", small);
                let l = self.new_file("large.jpg", large);
                json!({"@type": "messagePhoto",
                    "photo": {"@type": "photo", "has_stickers": false, "sizes": [
                        {"@type": "photoSize", "type": "s", "photo": s, "width": 90, "height": 60},
                        {"@type": "photoSize", "type": "x", "photo": l, "width": 1280, "height": 853}]},
                    "caption": {"@type": "formattedText", "text": "", "entities": []}})
            }
        }
    }

    fn auth(&self, kind: &str) {
        self.push(&json!({"@type": "updateAuthorizationState",
            "authorization_state": {"@type": kind}}));
    }

    fn ready(&mut self) {
        self.signed_in = true;
        self.push(&json!({"@type": "updateUser", "user": user(ME, "Demo User")}));
        self.push(&json!({"@type": "updateUser", "user": user(ALICE, "Alice Example")}));
        self.auth("authorizationStateReady");
    }

    fn error(code: i64, message: &str) -> Value {
        json!({"@type": "error", "code": code, "message": message})
    }

    fn find(&mut self, chat: i64, id: i64) -> Option<&mut Value> {
        self.messages
            .get_mut(&chat)?
            .iter_mut()
            .find(|m| m["id"] == id)
    }

    #[allow(clippy::too_many_lines)] // one arm per request
    fn handle(&mut self, req: &Value) -> Option<Value> {
        let t = req["@type"].as_str().unwrap_or("").to_string();
        self.requests.push(req.clone());
        if let Some((code, msg)) = self.knobs.fail.get(&t) {
            return Some(Self::error(*code, msg));
        }
        let ok = json!({"@type": "ok"});
        let chat = req["chat_id"].as_i64().unwrap_or(0);
        let mid = req["message_id"].as_i64().unwrap_or(0);
        match t.as_str() {
            "getOption" => Some(json!({"@type": "optionValueString",
                "value": self.knobs.version})),
            "setTdlibParameters" => {
                self.params_seen.push(req.clone());
                if self.signed_in {
                    self.ready();
                } else {
                    self.auth("authorizationStateWaitPhoneNumber");
                }
                Some(ok)
            }
            "setAuthenticationPhoneNumber" => {
                if req["phone_number"] != PHONE {
                    return Some(Self::error(400, "PHONE_NUMBER_INVALID"));
                }
                self.push(
                    &json!({"@type": "updateAuthorizationState", "authorization_state": {
                    "@type": if self.knobs.register { "authorizationStateWaitRegistration" }
                             else { "authorizationStateWaitCode" },
                    "code_info": {"@type": "authenticationCodeInfo", "timeout": 60}}}),
                );
                Some(ok)
            }
            "checkAuthenticationCode" => {
                if req["code"] != CODE {
                    return Some(Self::error(400, "PHONE_CODE_INVALID"));
                }
                if self.knobs.two_step {
                    self.push(
                        &json!({"@type": "updateAuthorizationState", "authorization_state": {
                        "@type": "authorizationStateWaitPassword", "password_hint": "a hint"}}),
                    );
                } else {
                    self.ready();
                }
                Some(ok)
            }
            "checkAuthenticationPassword" => {
                if req["password"] != PASSWORD {
                    return Some(Self::error(400, "PASSWORD_HASH_INVALID"));
                }
                self.ready();
                Some(ok)
            }
            "getMe" => Some(user(ME, "Demo User")),
            "loadChats" => {
                if let Some(step) = self.knobs.load_step {
                    if self.loaded >= self.chats.len() {
                        return Some(Self::error(404, "Not Found"));
                    }
                    let limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                    self.loaded = (self.loaded + limit.min(step)).min(self.chats.len());
                }
                for c in &self.chats {
                    self.push(&json!({"@type": "updateNewChat", "chat": c}));
                }
                Some(ok)
            }
            "getChats" => {
                let mut limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                if self.knobs.load_step.is_some() {
                    limit = limit.min(self.loaded);
                }
                let ids: Vec<i64> = self
                    .chats
                    .iter()
                    .filter_map(|c| c["id"].as_i64())
                    .take(limit)
                    .collect();
                Some(json!({"@type": "chats", "total_count": ids.len(), "chat_ids": ids}))
            }
            "searchChatsOnServer" => {
                let q = req["query"].as_str().unwrap_or_default().to_lowercase();
                let limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                let ids: Vec<i64> = self
                    .chats
                    .iter()
                    .filter(|c| {
                        c["title"]
                            .as_str()
                            .is_some_and(|t| !q.is_empty() && t.to_lowercase().contains(&q))
                    })
                    .filter_map(|c| c["id"].as_i64())
                    .take(limit)
                    .collect();
                Some(json!({"@type": "chats", "total_count": ids.len(), "chat_ids": ids}))
            }
            "getChat" => Some(
                self.chats
                    .iter()
                    .find(|c| c["id"] == chat)
                    .cloned()
                    .unwrap_or_else(|| Self::error(400, "CHAT_ID_INVALID")),
            ),
            "getChatHistory" => {
                let from = req["from_message_id"].as_i64().unwrap_or(0);
                let mut limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                if self.knobs.short_history {
                    self.knobs.short_history = false;
                    limit = limit.min(1);
                }
                let list: Vec<Value> = self
                    .messages
                    .get(&chat)
                    .into_iter()
                    .flatten()
                    .rev()
                    .filter(|m| from == 0 || m["id"].as_i64().unwrap_or(0) < from)
                    .take(limit)
                    .cloned()
                    .collect();
                Some(json!({"@type": "messages", "total_count": list.len(), "messages": list}))
            }
            "getMessage" => Some(
                self.find(chat, mid)
                    .map_or_else(|| Self::error(400, "MESSAGE_ID_INVALID"), |m| m.clone()),
            ),
            "sendMessage" => {
                if !self.chats.iter().any(|c| c["id"] == chat) {
                    return Some(Self::error(400, "CHAT_ID_INVALID"));
                }
                let temp = self.fresh_id() + 1; // local ids are not server ids
                let input = &req["input_message_content"];
                let mut m = if input["@type"] == "inputMessageVoiceNote" {
                    let path = std::path::PathBuf::from(
                        input["voice_note"]["path"].as_str().unwrap_or_default(),
                    );
                    let Ok(bytes) = std::fs::read(&path) else {
                        return Some(Self::error(400, "Wrong remote file identifier specified"));
                    };
                    self.uploads
                        .push(("voice-note.ogg".to_string(), bytes.clone()));
                    let file = self.new_file("voice-note.ogg", bytes);
                    with_message(
                        chat,
                        temp,
                        ME,
                        true,
                        json!({"@type": "messageVoiceNote",
                            "voice_note": {"@type": "voiceNote", "duration": input["duration"],
                                "waveform": input["waveform"], "mime_type": "audio/ogg", "voice": file},
                            "caption": {"@type": "formattedText", "text": "", "entities": []}}),
                    )
                } else if input["@type"] == "inputMessagePoll" {
                    let poll_id = self.fresh_id();
                    let options: Vec<Value> = input["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|o| {
                            json!({"@type": "pollOption", "text": o, "voter_count": 0,
                            "vote_percentage": 0, "is_chosen": false})
                        })
                        .collect();
                    with_message(
                        chat,
                        temp,
                        ME,
                        true,
                        json!({"@type": "messagePoll", "poll": {"@type": "poll", "id": poll_id,
                            "question": input["question"], "options": options,
                            "total_voter_count": 0, "is_anonymous": input["is_anonymous"],
                            "type": input["type"], "is_closed": false}}),
                    )
                } else if input["@type"] == "inputMessageDocument" {
                    // TDLib reads the file where it is, here and now.
                    let path = std::path::PathBuf::from(
                        input["document"]["path"].as_str().unwrap_or_default(),
                    );
                    let Ok(bytes) = std::fs::read(&path) else {
                        return Some(Self::error(400, "Wrong remote file identifier specified"));
                    };
                    let name = path
                        .file_name()
                        .map_or_default(|n| n.to_string_lossy().into_owned());
                    self.uploads.push((name.clone(), bytes.clone()));
                    let file = self.new_file(&name, bytes);
                    with_message(
                        chat,
                        temp,
                        ME,
                        true,
                        json!({"@type": "messageDocument",
                            "document": {"@type": "document", "file_name": name, "mime_type": "",
                                "thumbnail": null, "document": file},
                            "caption": {"@type": "formattedText", "text": "", "entities": []}}),
                    )
                } else {
                    let content = &input["text"];
                    let mut m = text(chat, temp, ME, true, content["text"].as_str().unwrap_or(""));
                    m["content"]["text"]["entities"] = content["entities"].clone();
                    m
                };
                if let Some(q) = req["reply_to"]["message_id"].as_i64() {
                    m["reply_to"] = json!({"@type": "messageReplyToMessage", "chat_id": chat,
                        "message_id": q});
                }
                let mut pending = m.clone();
                pending["sending_state"] = json!({"@type": "messageSendingStatePending"});
                self.push(&json!({"@type": "updateNewMessage", "message": pending}));
                if self.knobs.offline {
                    return Some(pending);
                }
                if self.knobs.failed_at_once {
                    pending["sending_state"] = json!({"@type": "messageSendingStateFailed",
                        "error": {"code": 403, "message": "CHAT_WRITE_FORBIDDEN"}});
                    return Some(pending);
                }
                if let Some((code, msg)) = self.knobs.reject_send {
                    self.out_late(
                        json!({"@type": "updateMessageSendFailed", "message": pending,
                        "old_message_id": temp, "error": {"code": code, "message": msg}}),
                    );
                    return Some(pending);
                }
                let real = self.fresh_id();
                m["id"] = json!(real);
                self.messages.entry(chat).or_default().push(m.clone());
                self.out_late(json!({"@type": "updateMessageSendSucceeded", "message": m,
                    "old_message_id": temp}));
                Some(pending)
            }
            "setPollAnswer" | "stopPoll" => {
                let chosen: Vec<i64> = req["option_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect();
                let stop = t == "stopPoll";
                let Some(m) = self.find(chat, mid) else {
                    return Some(Self::error(400, "MESSAGE_ID_INVALID"));
                };
                if m["content"]["@type"] != "messagePoll" {
                    return Some(Self::error(400, "MESSAGE_ID_INVALID"));
                }
                let poll = &mut m["content"]["poll"];
                if stop {
                    poll["is_closed"] = json!(true);
                } else {
                    let options = poll["options"].as_array_mut().unwrap();
                    for (i, o) in options.iter_mut().enumerate() {
                        let was = o["is_chosen"].as_bool().unwrap_or(false);
                        let now = chosen.contains(&i64::try_from(i).unwrap_or(-1));
                        let n = o["voter_count"].as_i64().unwrap_or(0) + i64::from(now)
                            - i64::from(was);
                        o["voter_count"] = json!(n.max(0));
                        o["is_chosen"] = json!(now);
                    }
                }
                let update = json!({"@type": "updatePoll", "poll": poll.clone()});
                let reply = m.clone();
                self.push(&update);
                Some(reply)
            }
            "editMessageText" => {
                let body = req["input_message_content"]["text"].clone();
                let Some(m) = self.find(chat, mid) else {
                    return Some(Self::error(400, "MESSAGE_ID_INVALID"));
                };
                m["content"]["text"] = body;
                m["edit_date"] = json!(1_700_001_000);
                let reply = m.clone();
                self.push(&json!({"@type": "updateMessageContent", "chat_id": chat,
                    "message_id": mid, "new_content": reply["content"]}));
                self.push(&json!({"@type": "updateMessageEdited", "chat_id": chat,
                    "message_id": mid, "edit_date": 1_700_001_000}));
                Some(reply)
            }
            "deleteMessages" => {
                let ids: Vec<i64> = req["message_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect();
                if let Some(list) = self.messages.get_mut(&chat) {
                    list.retain(|m| !ids.contains(&m["id"].as_i64().unwrap_or(0)));
                }
                self.push(&json!({"@type": "updateDeleteMessages", "chat_id": chat,
                    "message_ids": ids, "is_permanent": true, "from_cache": false}));
                Some(ok)
            }
            "addMessageReaction" | "removeMessageReaction" => {
                let emoji = req["reaction_type"]["emoji"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let add = t == "addMessageReaction";
                let Some(m) = self.find(chat, mid) else {
                    return Some(Self::error(400, "MESSAGE_ID_INVALID"));
                };
                let list = if add {
                    vec![
                        json!({"type": {"@type": "reactionTypeEmoji", "emoji": emoji},
                        "total_count": 1, "is_chosen": true}),
                    ]
                } else {
                    Vec::new()
                };
                m["interaction_info"] = json!({"reactions": {"reactions": list}});
                let info = m["interaction_info"].clone();
                self.push(
                    &json!({"@type": "updateMessageInteractionInfo", "chat_id": chat,
                    "message_id": mid, "interaction_info": info}),
                );
                Some(ok)
            }
            "pinChatMessage" | "unpinChatMessage" => {
                let pin = t == "pinChatMessage";
                let Some(m) = self.find(chat, mid) else {
                    return Some(Self::error(400, "MESSAGE_ID_INVALID"));
                };
                m["is_pinned"] = json!(pin);
                self.push(&json!({"@type": "updateMessageIsPinned", "chat_id": chat,
                    "message_id": mid, "is_pinned": pin}));
                Some(ok)
            }
            "searchChatMessages" => {
                if req["filter"]["@type"] != "searchMessagesFilterPinned" {
                    return Some(Self::error(400, "FILTER_UNSUPPORTED"));
                }
                let limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                let list: Vec<Value> = self
                    .messages
                    .get(&chat)
                    .into_iter()
                    .flatten()
                    .rev()
                    .filter(|m| m["is_pinned"] == true)
                    .take(limit)
                    .cloned()
                    .collect();
                Some(
                    json!({"@type": "foundChatMessages", "total_count": list.len(),
                    "messages": list, "next_from_message_id": 0}),
                )
            }
            "viewMessages" => {
                self.push(&json!({"@type": "updateChatReadInbox", "chat_id": chat,
                    "last_read_inbox_message_id": req["message_ids"][0], "unread_count": 0}));
                Some(ok)
            }
            "toggleChatIsMarkedAsUnread" => {
                let marked = req["is_marked_as_unread"].as_bool().unwrap_or(false);
                if let Some(c) = self.chats.iter_mut().find(|c| c["id"] == chat) {
                    c["is_marked_as_unread"] = json!(marked);
                }
                self.push(
                    &json!({"@type": "updateChatIsMarkedAsUnread", "chat_id": chat,
                    "is_marked_as_unread": marked}),
                );
                Some(ok)
            }
            "setChatNotificationSettings" => {
                if let Some(c) = self.chats.iter_mut().find(|c| c["id"] == chat) {
                    c["notification_settings"] = req["notification_settings"].clone();
                }
                self.push(
                    &json!({"@type": "updateChatNotificationSettings", "chat_id": chat,
                    "notification_settings": req["notification_settings"]}),
                );
                Some(ok)
            }
            "setAutoDownloadSettings" | "cancelDownloadFile" => Some(ok),
            "downloadFile" => {
                let id = req["file_id"].as_i64().unwrap_or(0);
                let Some((name, bytes)) = self.files.get(&id).cloned() else {
                    return Some(Self::error(400, "Invalid file identifier"));
                };
                let Some(dir) = self.files_dir() else {
                    return Some(Self::error(500, "No files directory"));
                };
                let dir = if self.knobs.download_outside {
                    dir.with_file_name("outside-files")
                } else {
                    dir.join("documents")
                };
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("{id}-{name}"));
                let cut = usize::from(self.knobs.short_download);
                let _ = std::fs::write(&path, &bytes[..bytes.len() - cut]);
                self.local.insert(id, path.clone());
                let mut file = remote_file(id, bytes.len());
                file["local"] = json!({"@type": "localFile", "path": path,
                    "can_be_downloaded": true, "is_downloading_active": false,
                    "is_downloading_completed": true, "downloaded_size": bytes.len()});
                self.push(&json!({"@type": "updateFile", "file": file}));
                Some(file)
            }
            "deleteFile" => {
                let id = req["file_id"].as_i64().unwrap_or(0);
                if let Some(path) = self.local.remove(&id) {
                    let _ = std::fs::remove_file(path);
                }
                Some(ok)
            }
            "logOut" => {
                self.signed_in = false;
                self.auth("authorizationStateLoggingOut");
                self.auth("authorizationStateClosed");
                Some(ok)
            }
            "close" => {
                self.auth("authorizationStateClosing");
                self.auth("authorizationStateClosed");
                None
            }
            _ => Some(Self::error(400, "METHOD_NOT_FOUND")),
        }
    }

    /// An update that comes after the answer of the request that caused it.
    fn out_late(&mut self, v: Value) {
        self.late.push(v);
    }
}

pub struct FakeTd {
    fake: Fake,
    rx: Mutex<Receiver<String>>,
}

impl TdClient for FakeTd {
    fn send(&self, request: &str) {
        let Ok(req) = serde_json::from_str::<Value>(request) else {
            return;
        };
        let mut w = self.fake.world();
        if w.knobs.mute && req["@type"] != "close" {
            w.requests.push(req);
            return;
        }
        let answer = w.handle(&req);
        if let (Some(mut a), Some(extra)) = (answer, req.get("@extra")) {
            a["@extra"] = extra.clone();
            w.push(&a);
        }
        for v in std::mem::take(&mut w.late) {
            w.push(&v);
        }
    }

    fn receive(&self, timeout: Duration) -> Option<String> {
        self.rx.lock().unwrap().recv_timeout(timeout).ok()
    }
}

/// A keyring that keeps its secret for the whole test (the real one is never
/// opened).
#[derive(Default)]
pub struct TestKeyring(pub crate::secret::MemoryStore);

impl crate::secret::SecretStore for TestKeyring {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        self.0.get()
    }
    fn set(&self, v: &str) -> std::result::Result<(), String> {
        self.0.set(v)
    }
    fn delete(&self) -> std::result::Result<(), String> {
        self.0.delete()
    }
    fn is_keyring(&self) -> bool {
        true
    }
}
