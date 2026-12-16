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
    /// Any request of this type fails with this error.
    pub fail: HashMap<String, (i64, &'static str)>,
    /// The version `getOption` reports.
    pub version: String,
    /// Requests are not answered (a hung TDLib).
    pub mute: bool,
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
    out: Option<Sender<String>>,
    /// Updates that follow the answer of the request that caused them.
    late: Vec<Value>,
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
            out: None,
            late: Vec::new(),
        })))
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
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
            "getChats" => {
                for c in &self.chats {
                    self.push(&json!({"@type": "updateNewChat", "chat": c}));
                }
                let limit = usize::try_from(req["limit"].as_i64().unwrap_or(0)).unwrap_or(0);
                let ids: Vec<i64> = self
                    .chats
                    .iter()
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
                let content = &req["input_message_content"]["text"];
                let mut m = text(chat, temp, ME, true, content["text"].as_str().unwrap_or(""));
                m["content"]["text"]["entities"] = content["entities"].clone();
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
            "viewMessages" => {
                self.push(&json!({"@type": "updateChatReadInbox", "chat_id": chat,
                    "last_read_inbox_message_id": req["message_ids"][0], "unread_count": 0}));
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
