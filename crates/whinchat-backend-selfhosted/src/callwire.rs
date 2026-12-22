// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data of a Talk call as the server sends and takes it: the signaling settings (STUN and TURN
//! servers, the high-performance backend), the participants of a call, and the messages of the
//! internal signaling. Pure functions, no I/O; every text from the server is untrusted and
//! checked against bounds here, before anything else sees it.
//!
//! Endpoints (OCS v2, API v3 and v4 of Talk):
//!
//! * `GET  .../api/v3/signaling/settings`: STUN and TURN servers with time-limited credentials,
//!   the signaling mode and the address of the high-performance backend with its hello tokens.
//! * `POST .../api/v4/room/{token}/participants/active`: joins the conversation as a session
//!   (the answer holds the `sessionId`; the server keeps the session in a cookie).
//! * `POST|DELETE .../api/v4/call/{token}`: joins and leaves the call (`flags`: 1 in call,
//!   2 audio, 4 video); `GET` lists who is in it.
//! * `GET  .../api/v3/signaling/{token}`: long poll of the internal signaling; answers a list of
//!   `{"type": "usersInRoom" | "message" | ..., "data": ...}`.
//! * `POST .../api/v3/signaling/{token}`: sends `{"messages": "<json list of {ev, fn, sessionId}>"}`.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Value, json};
use whinchat_protocol::calls::{MAX_CALL_TEXT, MAX_ICE_SERVERS, MAX_ICE_URLS, MAX_SIGNAL_BYTES};
use whinchat_protocol::{CallSignal, Error, ErrorKind, IceServer, Result};

/// The in-call flags of Talk (`participantFlags`, `inCall`).
pub mod flags {
    /// Joined the call.
    pub const IN_CALL: i64 = 1;
    /// Sends audio.
    pub const WITH_AUDIO: i64 = 2;
    /// Sends video.
    pub const WITH_VIDEO: i64 = 4;
}

/// The longest session id read (Nextcloud's are 512 characters).
pub const MAX_SESSION_ID: usize = 1024;
/// The most items read from one pull answer.
pub const MAX_PULLED: usize = 256;
/// The most participants read from one list.
pub const MAX_ROSTER: usize = 512;
/// The longest candidate line taken.
pub const MAX_CANDIDATE: usize = 4096;
/// The longest `sid` taken.
pub const MAX_SID: usize = 128;

fn bad() -> Error {
    Error::new(ErrorKind::Service, "The server's answer was not understood")
}

/// Whether `s` can be a session id of Nextcloud or of the signaling server: it goes into JSON
/// and into maps, nothing else, so printable ASCII without spaces is all that is accepted.
#[must_use]
pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_SESSION_ID && s.bytes().all(|b| b.is_ascii_graphic())
}

fn valid_sid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SID
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=' | b'+'))
}

/// Whether `url` is a STUN or TURN address a media engine can be given.
fn valid_ice_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    matches!(scheme, "stun" | "stuns" | "turn" | "turns")
        && !rest.is_empty()
        && url.len() <= MAX_CALL_TEXT
        && url.bytes().all(|b| b.is_ascii_graphic())
}

// ---------------------------------------------------------------- signaling settings

/// What `signaling/settings` says, bounded and checked.
#[derive(Clone, Default)]
#[allow(
    dead_code,
    reason = "the hello tokens are read by the signaling-server path"
)]
pub struct CallSettings {
    /// STUN and TURN servers (at most [`MAX_ICE_SERVERS`]).
    pub ice: Vec<IceServer>,
    /// The address of the high-performance backend (`wss://...`), when the server has one.
    pub server: Option<String>,
    /// `true`: the server's signaling mode is `external` (the internal signaling is switched off).
    pub external: bool,
    /// The token of the hello of version 2 of the high-performance backend.
    pub hello_v2_token: Option<String>,
    /// The user id and ticket of the hello of version 1.
    pub hello_v1: Option<(String, String)>,
}

impl std::fmt::Debug for CallSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The tokens and tickets are credentials; the ICE servers print without theirs.
        f.debug_struct("CallSettings")
            .field("ice", &self.ice)
            .field("server", &self.server)
            .field("external", &self.external)
            .finish_non_exhaustive()
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The settings from the body of the server's answer.
pub fn parse_settings(body: &[u8]) -> Result<CallSettings> {
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let data = v.pointer("/ocs/data").ok_or_else(bad)?;
    if !data.is_object() {
        return Err(bad());
    }
    let mut ice: Vec<IceServer> = Vec::new();
    let list = |key: &str| -> Vec<&Value> {
        data.get(key)
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |a| a.iter().take(MAX_ICE_SERVERS * 2).collect())
    };
    for (key, turn) in [("stunservers", false), ("turnservers", true)] {
        for s in list(key) {
            let urls: Vec<String> = s
                .get("urls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|u| valid_ice_url(u))
                .take(MAX_ICE_URLS)
                .map(str::to_string)
                .collect();
            if urls.is_empty() {
                continue;
            }
            let username = text(s, "username").map(str::to_string);
            let credential = text(s, "credential").map(str::to_string);
            let relay = urls
                .iter()
                .any(|u| u.starts_with("turn:") || u.starts_with("turns:"));
            if relay
                && (username.as_deref().is_none_or(|u| u.len() > MAX_CALL_TEXT)
                    || credential
                        .as_deref()
                        .is_none_or(|c| c.len() > MAX_CALL_TEXT))
            {
                // A relay without a usable login cannot be used, and a STUN entry must not carry
                // one.
                continue;
            }
            if !turn && !urls.iter().all(|u| u.starts_with("stun")) {
                continue;
            }
            if ice.len() < MAX_ICE_SERVERS {
                ice.push(IceServer {
                    urls,
                    username: relay.then_some(username).flatten(),
                    credential: relay.then_some(credential).flatten(),
                });
            }
        }
    }
    let server = text(data, "server")
        .filter(|s| !s.is_empty() && s.len() <= MAX_CALL_TEXT)
        .map(str::to_string);
    let mode = text(data, "signalingMode").unwrap_or("");
    let external = server.is_some() && mode != "internal";
    let hello = data.get("helloAuthParams");
    let hello_v2_token = hello
        .and_then(|h| h.pointer("/2.0/token"))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.len() <= 8192)
        .map(str::to_string);
    let hello_v1 = hello.and_then(|h| h.get("1.0")).and_then(|h| {
        let user = text(h, "userid")?;
        let ticket = text(h, "ticket")?;
        (user.len() <= MAX_CALL_TEXT && ticket.len() <= 8192)
            .then(|| (user.to_string(), ticket.to_string()))
    });
    Ok(CallSettings {
        ice,
        server,
        external,
        hello_v2_token,
        hello_v1,
    })
}

// ---------------------------------------------------------------- participants

/// One participant of a call (or of the room).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Participant {
    pub session_id: String,
    /// The Nextcloud user id; `None` for a guest.
    pub user_id: Option<String>,
    pub name: String,
    /// The in-call flags (see [`flags`]); 0 is not in the call.
    pub in_call: i64,
}

impl Participant {
    #[must_use]
    pub fn in_call(&self) -> bool {
        self.in_call & flags::IN_CALL != 0
    }
}

fn participant(v: &Value) -> Option<Participant> {
    let session_id = text(v, "sessionId")?;
    if !valid_session_id(session_id) {
        return None;
    }
    let user_id = text(v, "userId")
        .or_else(|| {
            (text(v, "actorType") == Some("users"))
                .then(|| text(v, "actorId"))
                .flatten()
        })
        .filter(|u| !u.is_empty() && u.len() <= MAX_CALL_TEXT)
        .map(str::to_string);
    let name = text(v, "displayName")
        .unwrap_or("")
        .chars()
        .take(128)
        .collect();
    // `inCall` is a number in the signaling lists; the call list has no flag (everybody listed is
    // in the call).
    let in_call = v
        .get("inCall")
        .and_then(Value::as_i64)
        .unwrap_or(flags::IN_CALL);
    Some(Participant {
        session_id: session_id.to_string(),
        user_id,
        name,
        in_call,
    })
}

fn participants(v: &Value) -> Vec<Participant> {
    v.as_array()
        .into_iter()
        .flatten()
        .take(MAX_ROSTER)
        .filter_map(participant)
        .collect()
}

/// The answer of `GET call/{token}`: who is in the call.
pub fn parse_call_list(body: &[u8]) -> Result<Vec<Participant>> {
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    Ok(participants(v.pointer("/ocs/data").ok_or_else(bad)?))
}

/// The answer of joining the conversation: the session id (and nothing else is used).
pub fn parse_joined_room(body: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    text(v.pointer("/ocs/data").ok_or_else(bad)?, "sessionId")
        .filter(|s| valid_session_id(s))
        .map(str::to_string)
        .ok_or_else(bad)
}

// ---------------------------------------------------------------- pulled messages

/// What a signaling message carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Offer(String),
    Answer(String),
    Candidate(String),
    /// A candidate message without a candidate: the sender has no more.
    EndOfCandidates,
    /// `requestoffer`, `sendoffer` of the high-performance backend.
    RequestOffer,
}

/// One message between two sessions of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallMessage {
    pub from: String,
    pub to: String,
    pub sid: String,
    pub kind: MsgKind,
}

/// One item of a pull answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pulled {
    /// The sessions of the room.
    Roster(Vec<Participant>),
    Message(CallMessage),
    /// The session or the conversation was taken away.
    Disinvite,
}

/// The message in `data` (an object, or the string of one): `from` and `to` are the sessions the
/// server (internal signaling) or the signaling backend (`sender`) names. Messages of another
/// room type than `video` (screen sharing) and of types this client does not use give `None`.
#[must_use]
pub fn parse_message(data: &Value, sender: Option<&str>) -> Option<CallMessage> {
    let owned;
    let obj = match data {
        Value::String(s) if s.len() <= 2 * MAX_SIGNAL_BYTES => {
            owned = serde_json::from_str::<Value>(s).ok()?;
            &owned
        }
        Value::Object(_) => data,
        _ => return None,
    };
    let kind = text(obj, "type")?;
    if let Some(room) = text(obj, "roomType")
        && room != "video"
    {
        return None;
    }
    // The internal signaling stamps `from` itself; the backend names the sender outside.
    let from = sender.or_else(|| text(obj, "from"))?;
    let to = text(obj, "to").unwrap_or("");
    if !valid_session_id(from) || (!to.is_empty() && !valid_session_id(to)) {
        return None;
    }
    let sid = text(obj, "sid").unwrap_or("");
    if !sid.is_empty() && !valid_sid(sid) {
        return None;
    }
    let payload = obj.get("payload");
    let sdp = || {
        payload
            .and_then(|p| text(p, "sdp"))
            .filter(|s| !s.is_empty() && s.len() <= MAX_SIGNAL_BYTES)
            .map(str::to_string)
    };
    let kind = match kind {
        "offer" => MsgKind::Offer(sdp()?),
        "answer" => MsgKind::Answer(sdp()?),
        "candidate" => {
            let c = payload.and_then(|p| p.get("candidate"));
            let line = c
                .and_then(|c| c.as_str().or_else(|| text(c, "candidate")))
                .unwrap_or("");
            if line.is_empty() {
                MsgKind::EndOfCandidates
            } else if line.len() <= MAX_CANDIDATE && !line.bytes().any(|b| b.is_ascii_control()) {
                MsgKind::Candidate(line.strip_prefix("a=").unwrap_or(line).to_string())
            } else {
                return None;
            }
        }
        "requestoffer" | "sendoffer" => MsgKind::RequestOffer,
        _ => return None,
    };
    Some(CallMessage {
        from: from.to_string(),
        to: to.to_string(),
        sid: sid.to_string(),
        kind,
    })
}

/// The pull answer: the items it holds, in order. Items of a type this client does not know are
/// left out; an item that does not parse is left out too (one hostile message must not hide the
/// others).
pub fn parse_pull(body: &[u8]) -> Result<Vec<Pulled>> {
    #[derive(Deserialize)]
    struct Item {
        #[serde(rename = "type", default)]
        kind: String,
        #[serde(default)]
        data: Value,
    }
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let items = v
        .pointer("/ocs/data")
        .and_then(Value::as_array)
        .ok_or_else(bad)?;
    let mut out = Vec::new();
    for raw in items.iter().take(MAX_PULLED) {
        let Ok(item) = Item::deserialize(raw) else {
            continue;
        };
        match item.kind.as_str() {
            "usersInRoom" => out.push(Pulled::Roster(participants(&item.data))),
            "message" => {
                if let Some(m) = parse_message(&item.data, None) {
                    out.push(Pulled::Message(m));
                }
            }
            "disinvite" => out.push(Pulled::Disinvite),
            _ => {}
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- what is sent

/// The first `a=mid:` of an offer or answer: the media section whose transport the whole bundle
/// uses, which every trickled candidate must name.
#[must_use]
pub fn first_mid(signal: &CallSignal) -> Option<String> {
    let (CallSignal::Offer(sdp) | CallSignal::Answer(sdp)) = signal else {
        return None;
    };
    sdp.lines()
        .find_map(|l| l.trim_end().strip_prefix("a=mid:"))
        .filter(|m| !m.is_empty() && m.len() <= 32 && m.bytes().all(|b| b.is_ascii_graphic()))
        .map(str::to_string)
}

/// The `data` of a signaling message that carries `signal` from this session to `to`. `mid`: the
/// first media section of the connection's SDP ([`first_mid`]); a peer that bundles drops a
/// candidate that names another one (Janus does, and so does a browser).
#[must_use]
pub fn message_data(to: &str, sid: &str, signal: &CallSignal, mid: Option<&str>) -> Option<Value> {
    let mut data = json!({ "to": to, "sid": sid, "roomType": "video" });
    let mid = mid.unwrap_or("0");
    let (kind, payload) = match signal {
        CallSignal::Offer(sdp) => ("offer", json!({ "type": "offer", "sdp": sdp })),
        CallSignal::Answer(sdp) => ("answer", json!({ "type": "answer", "sdp": sdp })),
        CallSignal::Candidate(c) => (
            "candidate",
            json!({ "candidate": { "candidate": c, "sdpMLineIndex": 0, "sdpMid": mid } }),
        ),
        CallSignal::EndOfCandidates => (
            "candidate",
            json!({ "candidate": { "candidate": "", "sdpMLineIndex": 0, "sdpMid": mid } }),
        ),
        _ => return None,
    };
    data["type"] = json!(kind);
    data["payload"] = payload;
    Some(data)
}

/// The body of `POST signaling/{token}` that sends `data` as this session (`sessionId` is the
/// session of the conversation, which the server compares with the one in its cookie).
#[must_use]
pub fn internal_body(own_session: &str, data: &Value) -> Value {
    let message = json!({ "ev": "message", "fn": data.to_string(), "sessionId": own_session });
    json!({ "messages": json!([message]).to_string() })
}

/// A random `sid` for a new peer connection.
#[must_use]
pub fn new_sid(seed: u64) -> String {
    // (Not secret: the sid names a connection between two sessions of one room.)
    format!("w{seed:016x}")
}

/// The sessions of `roster` that are in the call, other than `own` and other than another device
/// of the same user: ordered by session id, so a client that sees several picks the same.
#[must_use]
pub fn others_in_call<'a>(
    roster: &'a [Participant],
    own_session: &str,
    own_user: &str,
) -> Vec<&'a Participant> {
    let mut seen = BTreeSet::new();
    let mut v: Vec<&Participant> = roster
        .iter()
        .filter(|p| {
            p.in_call()
                && p.session_id != own_session
                && p.user_id.as_deref() != Some(own_user)
                && seen.insert(p.session_id.as_str())
        })
        .collect();
    v.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ocs(data: &str) -> Vec<u8> {
        format!(r#"{{"ocs":{{"meta":{{"status":"ok"}},"data":{data}}}}}"#).into_bytes()
    }

    #[test]
    fn settings_hand_out_stun_and_turn_with_their_login() {
        let s = parse_settings(&ocs(
            r#"{"signalingMode":"internal","server":"","stunservers":[{"urls":["stun:stun.example.invalid:3478"]}],
               "turnservers":[{"urls":["turn:turn.example.invalid:3478?transport=udp","turns:turn.example.invalid:5349?transport=tcp"],
                               "username":"1700000000:alice","credential":"c3cr3t"}]}"#,
        ))
        .unwrap();
        assert_eq!(s.ice.len(), 2);
        assert_eq!(s.ice[0].username, None);
        assert_eq!(s.ice[1].urls.len(), 2);
        assert_eq!(s.ice[1].credential.as_deref(), Some("c3cr3t"));
        assert!(!s.external && s.server.is_none());
        assert!(!format!("{s:?}").contains("c3cr3t"));
    }

    #[test]
    fn settings_drop_what_cannot_be_used() {
        let s = parse_settings(&ocs(
            r#"{"stunservers":[{"urls":["javascript:alert(1)","stun:ok.example.invalid"]},{"urls":["http://x"]}],
               "turnservers":[{"urls":["turn:nologin.example.invalid"]},
                              {"urls":["turn:ok.example.invalid"],"username":"u","credential":"c"},
                              {"urls":["stun:sneaky.example.invalid"],"username":"u","credential":"c"}]}"#,
        ))
        .unwrap();
        let urls: Vec<&str> = s.ice.iter().map(|i| i.urls[0].as_str()).collect();
        assert_eq!(
            urls,
            [
                "stun:ok.example.invalid",
                "turn:ok.example.invalid",
                "stun:sneaky.example.invalid"
            ]
        );
        // A STUN entry never carries a login.
        assert_eq!(s.ice[2].username, None);
    }

    #[test]
    fn settings_are_bounded_and_the_external_mode_needs_a_server() {
        let many: Vec<String> = (0..50)
            .map(|i| format!(r#"{{"urls":["stun:s{i}.example.invalid"]}}"#))
            .collect();
        let s = parse_settings(&ocs(&format!(
            r#"{{"stunservers":[{}],"server":"wss://hpb.example.invalid/spreed","signalingMode":"external",
               "helloAuthParams":{{"2.0":{{"token":"jwt"}},"1.0":{{"userid":"alice","ticket":"t"}}}}}}"#,
            many.join(",")
        )))
        .unwrap();
        assert_eq!(s.ice.len(), MAX_ICE_SERVERS);
        assert!(s.external);
        assert_eq!(s.hello_v2_token.as_deref(), Some("jwt"));
        assert_eq!(s.hello_v1, Some(("alice".into(), "t".into())));
        let internal = parse_settings(&ocs(
            r#"{"server":"wss://x.example.invalid","signalingMode":"internal"}"#,
        ))
        .unwrap();
        assert!(!internal.external);
        assert!(parse_settings(b"[]").is_err() && parse_settings(&ocs("7")).is_err());
    }

    #[test]
    fn a_pull_answer_gives_roster_and_messages() {
        let offer = r#"{"from":"peer-1","to":"me","type":"offer","roomType":"video","sid":"s1","payload":{"type":"offer","sdp":"v=0"}}"#;
        let cand = r#"{"from":"peer-1","to":"me","type":"candidate","roomType":"video","sid":"s1","payload":{"candidate":{"candidate":"candidate:1 1 UDP 1 192.0.2.1 5000 typ host","sdpMLineIndex":0,"sdpMid":"0"}}}"#;
        let body = ocs(&format!(
            r#"[{{"type":"message","data":{}}},{{"type":"message","data":{}}},
               {{"type":"usersInRoom","data":[{{"inCall":7,"sessionId":"me","userId":"alice"}},{{"inCall":0,"sessionId":"peer-1","userId":"bob"}}]}},
               {{"type":"disinvite"}},{{"type":"nonsense","data":1}}]"#,
            serde_json::to_string(offer).unwrap(),
            serde_json::to_string(cand).unwrap()
        ));
        let got = parse_pull(&body).unwrap();
        assert_eq!(got.len(), 4);
        assert_eq!(
            got[0],
            Pulled::Message(CallMessage {
                from: "peer-1".into(),
                to: "me".into(),
                sid: "s1".into(),
                kind: MsgKind::Offer("v=0".into())
            })
        );
        assert!(
            matches!(&got[1], Pulled::Message(m) if matches!(&m.kind, MsgKind::Candidate(c) if c.starts_with("candidate:1")))
        );
        assert!(
            matches!(&got[2], Pulled::Roster(r) if r.len() == 2 && r[0].in_call() && !r[1].in_call())
        );
        assert_eq!(got[3], Pulled::Disinvite);
    }

    #[test]
    fn hostile_messages_are_dropped_one_by_one() {
        let good = r#"{"from":"p","type":"answer","roomType":"video","sid":"s","payload":{"type":"answer","sdp":"v=0"}}"#;
        let huge = format!(
            r#"{{"from":"p","type":"offer","roomType":"video","payload":{{"sdp":"{}"}}}}"#,
            "x".repeat(MAX_SIGNAL_BYTES + 1)
        );
        let cases: Vec<Value> = vec![
            json!("not json"),
            json!(7),
            json!(null),
            json!({"from":"p","type":"offer","roomType":"video","payload":{}}),
            json!({"from":"p q","type":"answer","roomType":"video","payload":{"sdp":"v=0"}}),
            json!({"from":"p","type":"answer","roomType":"screen","payload":{"sdp":"v=0"}}),
            json!({"from":"p","type":"answer","roomType":"video","sid":"a b","payload":{"sdp":"v=0"}}),
            json!({"from":"p","type":"candidate","roomType":"video","payload":{"candidate":{"candidate":"a\nb"}}}),
            json!({"from":"p","type":["offer"],"roomType":"video"}),
            json!({"type":"offer","roomType":"video","payload":{"sdp":"v=0"}}),
            json!(huge),
            json!("x".repeat(3 * MAX_SIGNAL_BYTES)),
        ];
        let mut items: Vec<String> = cases
            .iter()
            .map(|c| format!(r#"{{"type":"message","data":{c}}}"#))
            .collect();
        items.push(format!(
            r#"{{"type":"message","data":{}}}"#,
            serde_json::to_string(good).unwrap()
        ));
        let got = parse_pull(&ocs(&format!("[{}]", items.join(",")))).unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(parse_pull(b"{").is_err() && parse_pull(&ocs("{}")).is_err());
    }

    #[test]
    fn a_pull_answer_is_bounded() {
        let one = r#"{"type":"usersInRoom","data":[]}"#;
        let body = ocs(&format!("[{}]", vec![one; MAX_PULLED + 50].join(",")));
        assert_eq!(parse_pull(&body).unwrap().len(), MAX_PULLED);
        let users: Vec<String> = (0..MAX_ROSTER + 10)
            .map(|i| format!(r#"{{"sessionId":"s{i}","inCall":1}}"#))
            .collect();
        let body = ocs(&format!(
            r#"[{{"type":"usersInRoom","data":[{}]}}]"#,
            users.join(",")
        ));
        assert!(
            matches!(&parse_pull(&body).unwrap()[0], Pulled::Roster(r) if r.len() == MAX_ROSTER)
        );
    }

    #[test]
    fn candidates_end_with_an_empty_line_and_lose_their_prefix() {
        let m = |c: Value| {
            parse_message(
                &json!({"from":"p","type":"candidate","roomType":"video","payload":{"candidate":c}}),
                None,
            )
            .map(|m| m.kind)
        };
        assert_eq!(m(json!({"candidate":""})), Some(MsgKind::EndOfCandidates));
        assert_eq!(m(json!(null)), Some(MsgKind::EndOfCandidates));
        assert_eq!(
            m(json!({"candidate":"a=candidate:1 1 UDP 1 192.0.2.1 9 typ host"})),
            Some(MsgKind::Candidate(
                "candidate:1 1 UDP 1 192.0.2.1 9 typ host".into()
            ))
        );
    }

    #[test]
    fn a_candidate_names_the_first_media_section_of_its_connection() {
        let offer = CallSignal::Offer("v=0\r\na=group:BUNDLE a1b v2c\r\nm=audio 9 x\r\na=mid:a1b\r\nm=video 9 x\r\na=mid:v2c\r\n".into());
        let mid = first_mid(&offer);
        assert_eq!(mid.as_deref(), Some("a1b"));
        assert_eq!(
            first_mid(&CallSignal::Candidate("candidate:1".into())),
            None
        );
        assert_eq!(
            first_mid(&CallSignal::Answer("v=0\r\na=mid:\r\n".into())),
            None
        );
        let cand = CallSignal::Candidate("candidate:1 1 udp 1 192.0.2.1 9 typ host".into());
        let data = message_data("peer", "sid1", &cand, mid.as_deref()).unwrap();
        assert_eq!(data["payload"]["candidate"]["sdpMid"], "a1b");
        assert_eq!(data["payload"]["candidate"]["sdpMLineIndex"], 0);
        let data = message_data("peer", "sid1", &CallSignal::EndOfCandidates, None).unwrap();
        assert_eq!(data["payload"]["candidate"]["sdpMid"], "0");
    }

    #[test]
    fn what_is_sent_reads_back() {
        for signal in [
            CallSignal::Offer("v=0\r\n".into()),
            CallSignal::Answer("v=0\r\n".into()),
            CallSignal::Candidate("candidate:1 1 UDP 1 192.0.2.1 9 typ host".into()),
            CallSignal::EndOfCandidates,
        ] {
            let mut data = message_data("peer", "sid1", &signal, None).unwrap();
            data["from"] = json!("me");
            let back = parse_message(&data, None).unwrap();
            assert_eq!((back.to.as_str(), back.sid.as_str()), ("peer", "sid1"));
            let same = match (&signal, &back.kind) {
                (CallSignal::Offer(a), MsgKind::Offer(b))
                | (CallSignal::Answer(a), MsgKind::Answer(b))
                | (CallSignal::Candidate(a), MsgKind::Candidate(b)) => a == b,
                (CallSignal::EndOfCandidates, MsgKind::EndOfCandidates) => true,
                _ => false,
            };
            assert!(same, "{signal:?} -> {:?}", back.kind);
        }
        let body = internal_body("sess", &json!({"type":"offer"}));
        let list: Value = serde_json::from_str(body["messages"].as_str().unwrap()).unwrap();
        assert_eq!(list[0]["ev"], "message");
        assert_eq!(list[0]["sessionId"], "sess");
        assert_eq!(
            serde_json::from_str::<Value>(list[0]["fn"].as_str().unwrap()).unwrap()["type"],
            "offer"
        );
    }

    #[test]
    fn the_others_in_a_call_leave_out_this_user_and_those_not_in_the_call() {
        let p = |s: &str, u: &str, f: i64| Participant {
            session_id: s.into(),
            user_id: Some(u.into()),
            name: String::new(),
            in_call: f,
        };
        let roster = [
            p("b2", "bob", 3),
            p("a1", "alice", 3),
            p("a2", "alice", 3),
            p("c3", "carol", 0),
            p("b1", "bob", 7),
            p("b1", "bob", 7),
        ];
        let ids: Vec<&str> = others_in_call(&roster, "a1", "alice")
            .iter()
            .map(|p| p.session_id.as_str())
            .collect();
        assert_eq!(ids, ["b1", "b2"]);
    }

    #[test]
    fn joining_the_room_gives_a_checked_session_id() {
        assert_eq!(
            parse_joined_room(&ocs(r#"{"token":"abc","sessionId":"S3SS10N"}"#)).unwrap(),
            "S3SS10N"
        );
        assert!(parse_joined_room(&ocs(r#"{"sessionId":"a b"}"#)).is_err());
        assert!(parse_joined_room(&ocs("{}")).is_err());
        assert_eq!(
            parse_call_list(&ocs(r#"[{"sessionId":"x","actorType":"users","actorId":"bob","displayName":"Bob"},{"nope":1}]"#))
                .unwrap()
                .len(),
            1
        );
    }
}
