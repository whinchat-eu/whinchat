// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON of the signaling server's WebSocket (the "high-performance backend",
//! `strukturag/nextcloud-spreed-signaling`, API v1/v2): what is read from it and what is sent.
//! Pure functions; everything read is untrusted and bounded.
//!
//! Client to server: `hello` (version 2.0 with the JWT from the settings, or 1.0 with user id and
//! ticket), `room` (the Nextcloud session id of the conversation), `message` (to a session),
//! `bye`. Server to client: `welcome` (its features, among them `mcu`), `hello`, `room`,
//! `error`, `message` (from a session), `event` (`room` join and leave, `participants` update),
//! `bye`.

use serde_json::{Value, json};

use crate::callwire::{MAX_ROSTER, MAX_SESSION_ID, valid_session_id};

/// The largest text frame read (an SDP is at most 64 KiB; the rest is small).
pub const MAX_FRAME: usize = 256 * 1024;

/// A session that joined the room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// The signaling server's session id (what messages are addressed to).
    pub session: String,
    pub user_id: Option<String>,
    /// The Nextcloud session id of the conversation: what `participants` updates name.
    pub room_session: Option<String>,
    pub name: String,
}

/// An in-call change of one participant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InCall {
    /// The Nextcloud session id.
    pub room_session: String,
    pub flags: i64,
}

/// What the server sent.
#[derive(Clone, Debug, PartialEq)]
pub enum In {
    Welcome {
        mcu: bool,
    },
    Hello {
        id: String,
        session: String,
        mcu: bool,
    },
    Room {
        id: String,
    },
    Error {
        id: String,
        code: String,
    },
    /// A message from `from` (the server names the sender; whatever `data` says is not trusted).
    Message {
        from: String,
        data: Value,
    },
    Join(Vec<Joined>),
    Leave(Vec<String>),
    /// An update of the in-call flags; `all_left`: everybody left the call.
    Participants {
        all_left: bool,
        users: Vec<InCall>,
    },
    Bye,
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn short(s: &str) -> bool {
    s.len() <= 512
}

fn has_mcu(v: Option<&Value>) -> bool {
    v.and_then(|f| f.get("features"))
        .and_then(Value::as_array)
        .is_some_and(|f| f.iter().filter_map(Value::as_str).any(|f| f == "mcu"))
}

fn joined(v: &Value) -> Option<Joined> {
    let session = text(v, "sessionid").filter(|s| valid_session_id(s))?;
    let user_id = text(v, "userid")
        .filter(|u| !u.is_empty() && short(u))
        .map(str::to_string);
    let room_session = text(v, "roomsessionid")
        .filter(|s| valid_session_id(s))
        .map(str::to_string);
    let name = v
        .pointer("/user/displayname")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(128)
        .collect();
    Some(Joined {
        session: session.to_string(),
        user_id,
        room_session,
        name,
    })
}

/// One text frame of the server. `None` for what this client does not use or cannot read.
#[must_use]
pub fn parse(frame: &str) -> Option<In> {
    if frame.len() > MAX_FRAME {
        return None;
    }
    let v: Value = serde_json::from_str(frame).ok()?;
    let id = || {
        text(&v, "id")
            .filter(|i| short(i))
            .unwrap_or("")
            .to_string()
    };
    Some(match text(&v, "type")? {
        "welcome" => In::Welcome {
            mcu: has_mcu(v.get("welcome")),
        },
        "hello" => {
            let h = v.get("hello")?;
            In::Hello {
                id: id(),
                session: text(h, "sessionid")
                    .filter(|s| valid_session_id(s))?
                    .to_string(),
                mcu: has_mcu(h.get("server")),
            }
        }
        "room" => In::Room { id: id() },
        "error" => In::Error {
            id: id(),
            code: v
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(64)
                .collect(),
        },
        "bye" => In::Bye,
        "message" => {
            let m = v.get("message")?;
            let from = m
                .pointer("/sender/sessionid")
                .and_then(Value::as_str)
                .filter(|s| valid_session_id(s))?;
            In::Message {
                from: from.to_string(),
                data: m.get("data")?.clone(),
            }
        }
        "event" => {
            let e = v.get("event")?;
            match (text(e, "target")?, text(e, "type")?) {
                ("room", "join") => In::Join(
                    e.get("join")?
                        .as_array()?
                        .iter()
                        .take(MAX_ROSTER)
                        .filter_map(joined)
                        .collect(),
                ),
                ("room", "leave") => In::Leave(
                    e.get("leave")?
                        .as_array()?
                        .iter()
                        .take(MAX_ROSTER)
                        .filter_map(Value::as_str)
                        .filter(|s| valid_session_id(s))
                        .map(str::to_string)
                        .collect(),
                ),
                ("participants", "update") => {
                    let u = e.get("update")?;
                    let all_left = u.get("all").and_then(Value::as_bool) == Some(true)
                        && u.get("incall").and_then(Value::as_i64) == Some(0);
                    let users = u
                        .get("users")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .take(MAX_ROSTER)
                        .filter_map(|p| {
                            // Signaling server 2.x names the signaling session in `sessionId` and
                            // the Nextcloud one (what `roomsessionid` of a join names) in
                            // `nextcloudSessionId`; older ones send only the Nextcloud one.
                            Some(InCall {
                                room_session: text(p, "nextcloudSessionId")
                                    .or_else(|| text(p, "sessionId"))
                                    .filter(|s| valid_session_id(s))?
                                    .to_string(),
                                flags: p.get("inCall").and_then(Value::as_i64)?,
                            })
                        })
                        .collect();
                    In::Participants { all_left, users }
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// `hello` with the version 2.0 token of the settings; `backend` is the address of the
/// signaling backend of the Nextcloud server the signaling server asks to check it.
#[must_use]
pub fn hello_v2(id: &str, backend: &str, token: &str) -> String {
    json!({ "id": id, "type": "hello", "hello": {
        "version": "2.0", "auth": { "url": backend, "params": { "token": token } } } })
    .to_string()
}

/// `hello` with the version 1.0 user id and ticket.
#[must_use]
pub fn hello_v1(id: &str, backend: &str, user: &str, ticket: &str) -> String {
    json!({ "id": id, "type": "hello", "hello": {
        "version": "1.0", "auth": { "url": backend, "params": { "userid": user, "ticket": ticket } } } })
    .to_string()
}

/// `room`: join the conversation `token` with the Nextcloud session id `session`.
#[must_use]
pub fn room(id: &str, token: &str, session: &str) -> String {
    json!({ "id": id, "type": "room", "room": { "roomid": token, "sessionid": session } })
        .to_string()
}

/// `message` to the session `to`.
#[must_use]
pub fn message(id: &str, to: &str, data: &Value) -> String {
    debug_assert!(to.len() <= MAX_SESSION_ID);
    json!({ "id": id, "type": "message", "message": {
        "recipient": { "type": "session", "sessionid": to }, "data": data } })
    .to_string()
}

/// The data of a request for the offer of a publisher.
#[must_use]
pub fn request_offer() -> Value {
    json!({ "type": "requestoffer", "roomType": "video" })
}

#[must_use]
pub fn bye(id: &str) -> String {
    json!({ "id": id, "type": "bye", "bye": {} }).to_string()
}

/// The websocket address for the `server` of the settings: `https` becomes `wss`, `http` `ws`
/// (what Talk's own client does), the path gets `/spreed`. Only these four schemes, no
/// credentials, query or fragment.
#[must_use]
pub fn websocket_url(server: &str) -> Option<url::Url> {
    let mut u = url::Url::parse(server).ok()?;
    let scheme = match u.scheme() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        _ => return None,
    };
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return None;
    }
    u.host_str()?;
    // (`set_scheme` refuses a change between a special and a non-special scheme; these are all
    // special.)
    u.set_scheme(scheme).ok()?;
    let path = u.path().trim_end_matches('/');
    let path = if path.ends_with("/spreed") {
        path.to_string()
    } else {
        format!("{path}/spreed")
    };
    u.set_path(&path);
    Some(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_in_call_update_names_the_nextcloud_session() {
        // As signaling server 2.2 sends it (a join names the same session as `roomsessionid`).
        let u = parse(
            r#"{"type":"event","event":{"target":"participants","type":"update","update":{"roomid":"r1","users":[
            {"actorType":"users","sessionId":"sig-bob","nextcloudSessionId":"nc/bob+1","actorId":"bob","inCall":7,"userId":"bob"},
            {"sessionId":"nc-old","inCall":3}]}}}"#,
        );
        assert_eq!(
            u,
            Some(In::Participants {
                all_left: false,
                users: vec![
                    InCall {
                        room_session: "nc/bob+1".into(),
                        flags: 7
                    },
                    InCall {
                        room_session: "nc-old".into(),
                        flags: 3
                    }
                ]
            })
        );
    }

    #[test]
    fn the_server_messages_are_read() {
        assert_eq!(
            parse(r#"{"type":"welcome","welcome":{"features":["hello-v2","mcu"]}}"#),
            Some(In::Welcome { mcu: true })
        );
        assert_eq!(
            parse(r#"{"type":"welcome","welcome":{"features":["hello-v2"]}}"#),
            Some(In::Welcome { mcu: false })
        );
        assert_eq!(
            parse(
                r#"{"id":"1","type":"hello","hello":{"sessionid":"sig-me","resumeid":"r","version":"2.0","server":{"features":["mcu"]}}}"#
            ),
            Some(In::Hello {
                id: "1".into(),
                session: "sig-me".into(),
                mcu: true
            })
        );
        assert_eq!(
            parse(r#"{"id":"2","type":"error","error":{"code":"no_such_session","message":"x"}}"#),
            Some(In::Error {
                id: "2".into(),
                code: "no_such_session".into()
            })
        );
        let m = parse(
            r#"{"type":"message","message":{"sender":{"type":"session","sessionid":"sig-bob","userid":"bob"},"data":{"type":"offer"}}}"#,
        );
        assert!(matches!(m, Some(In::Message { from, .. }) if from == "sig-bob"));
        let j = parse(
            r#"{"type":"event","event":{"target":"room","type":"join","join":[
            {"sessionid":"sig-bob","userid":"bob","user":{"displayname":"Bob"},"roomsessionid":"nc-bob"},{"sessionid":"a b"}]}}"#,
        );
        assert_eq!(
            j,
            Some(In::Join(vec![Joined {
                session: "sig-bob".into(),
                user_id: Some("bob".into()),
                room_session: Some("nc-bob".into()),
                name: "Bob".into()
            }]))
        );
        assert_eq!(
            parse(
                r#"{"type":"event","event":{"target":"room","type":"leave","leave":["sig-bob",""]}}"#
            ),
            Some(In::Leave(vec!["sig-bob".into()]))
        );
        assert_eq!(
            parse(
                r#"{"type":"event","event":{"target":"participants","type":"update","update":{"roomid":"r","users":[{"sessionId":"nc-bob","inCall":7},{"inCall":1}]}}}"#
            ),
            Some(In::Participants {
                all_left: false,
                users: vec![InCall {
                    room_session: "nc-bob".into(),
                    flags: 7
                }]
            })
        );
        assert_eq!(
            parse(
                r#"{"type":"event","event":{"target":"participants","type":"update","update":{"roomid":"r","all":true,"incall":0}}}"#
            ),
            Some(In::Participants {
                all_left: true,
                users: vec![]
            })
        );
        assert_eq!(parse(r#"{"type":"bye","bye":{}}"#), Some(In::Bye));
    }

    #[test]
    fn hostile_frames_give_nothing() {
        for f in [
            "",
            "not json",
            "[]",
            "7",
            r#"{"type":7}"#,
            r#"{"type":"hello"}"#,
            r#"{"type":"hello","hello":{"sessionid":"a b"}}"#,
            r#"{"type":"message","message":{"data":{}}}"#,
            r#"{"type":"message","message":{"sender":{"sessionid":"x"}}}"#,
            r#"{"type":"event","event":{"target":"room","type":"join","join":"x"}}"#,
            r#"{"type":"event","event":{"target":"nothing","type":"join"}}"#,
            r#"{"type":"surprise"}"#,
        ] {
            assert_eq!(parse(f), None, "{f}");
        }
        assert_eq!(
            parse(&format!(
                r#"{{"type":"bye","x":"{}"}}"#,
                "x".repeat(MAX_FRAME)
            )),
            None
        );
        let many: Vec<String> = (0..MAX_ROSTER + 20)
            .map(|i| format!(r#"{{"sessionid":"s{i}"}}"#))
            .collect();
        let j = parse(&format!(
            r#"{{"type":"event","event":{{"target":"room","type":"join","join":[{}]}}}}"#,
            many.join(",")
        ));
        assert!(matches!(j, Some(In::Join(v)) if v.len() == MAX_ROSTER));
        // A session id longer than a call event may carry is not taken; one just short enough is.
        let join = |len: usize| {
            parse(&format!(
                r#"{{"type":"event","event":{{"target":"room","type":"join","join":[{{"sessionid":"{}"}}]}}}}"#,
                "s".repeat(len)
            ))
        };
        let peer = |len: usize| {
            whinchat_protocol::CallEvent::PeerLeft {
                call: whinchat_protocol::CallId("c".into()),
                peer: "s".repeat(len),
            }
            .is_sane()
        };
        assert!(matches!(join(600), Some(In::Join(v)) if v.is_empty()));
        assert!(!peer(600));
        assert!(matches!(join(MAX_SESSION_ID), Some(In::Join(v)) if v.len() == 1));
        assert!(peer(MAX_SESSION_ID));
    }

    #[test]
    fn the_client_messages_have_the_documented_shape() {
        let h: Value =
            serde_json::from_str(&hello_v2("1", "https://nc.example.invalid/ocs/x", "JWT"))
                .unwrap();
        assert_eq!(h["hello"]["version"], "2.0");
        assert_eq!(h["hello"]["auth"]["params"]["token"], "JWT");
        assert_eq!(
            h["hello"]["auth"]["url"],
            "https://nc.example.invalid/ocs/x"
        );
        let h: Value = serde_json::from_str(&hello_v1("1", "u", "alice", "tkt")).unwrap();
        assert_eq!(h["hello"]["auth"]["params"]["ticket"], "tkt");
        let r: Value = serde_json::from_str(&room("2", "tok", "nc-me")).unwrap();
        assert_eq!(
            (
                r["room"]["roomid"].as_str(),
                r["room"]["sessionid"].as_str()
            ),
            (Some("tok"), Some("nc-me"))
        );
        let m: Value = serde_json::from_str(&message("3", "sig-bob", &request_offer())).unwrap();
        assert_eq!(m["message"]["recipient"]["sessionid"], "sig-bob");
        assert_eq!(m["message"]["data"]["type"], "requestoffer");
        assert_eq!(
            serde_json::from_str::<Value>(&bye("4")).unwrap()["type"],
            "bye"
        );
    }

    #[test]
    fn the_websocket_address_follows_the_server_setting() {
        let u = |s: &str| websocket_url(s).map(|u| u.to_string());
        assert_eq!(
            u("https://hpb.example.invalid/standalone-signaling/").as_deref(),
            Some("wss://hpb.example.invalid/standalone-signaling/spreed")
        );
        assert_eq!(
            u("wss://hpb.example.invalid/spreed").as_deref(),
            Some("wss://hpb.example.invalid/spreed")
        );
        assert_eq!(
            u("http://127.0.0.1:8080").as_deref(),
            Some("ws://127.0.0.1:8080/spreed")
        );
        for bad in [
            "ftp://x.example.invalid",
            "https://u:p@x.example.invalid",
            "https://x.example.invalid/?a=1",
            "https://x.example.invalid/#f",
            "not a url",
            "file:///etc",
        ] {
            assert_eq!(u(bad), None, "{bad}");
        }
    }
}
