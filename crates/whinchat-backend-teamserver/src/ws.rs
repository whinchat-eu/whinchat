// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The WebSocket (`/api/v4/websocket`): the frames the server sends, read into [`Item`]s (a
//! pure step, fed by the fuzz target), and the connection itself.
//!
//! The connection is made by this crate, not by a library of its own: TCP (direct, or through
//! the proxy of the network settings with `CONNECT`), then TLS from `whinchat-tls` (TLS 1.2 at
//! least, the system's trust store, no switch to turn the verification off, the same check of
//! the key exchange as the HTTP requests), then the WebSocket handshake with the token in the
//! `Authorization` header (never in the address).

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use whinchat_protocol::{Error, ErrorKind, Presence, Result};
use whinchat_tls::route::Route;

use crate::api::{self, Post};
use crate::client::{Inner, Session, lock, proxy_credentials};
use crate::server::Server;

/// The largest frame accepted: a post is at most 16 383 characters; the rest is metadata.
const MAX_FRAME: usize = 4 << 20;
/// The most channels one `multiple_channels_viewed` frame is read for.
const MAX_VIEWED: usize = 100;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Broadcast {
    pub channel_id: String,
    pub user_id: String,
}

/// One frame of the server: an event, or the answer to an action of ours.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Frame {
    pub event: String,
    pub data: Value,
    pub broadcast: Broadcast,
}

/// What a frame means for the account.
#[derive(Debug, PartialEq)]
pub enum Item {
    /// The server accepted the connection.
    Hello,
    /// A new post. `mentions_me`: the server's mention data names the account.
    Posted {
        post: Post,
        mentions_me: bool,
    },
    /// A post was edited (or pinned, unpinned).
    Edited(Post),
    /// A post was deleted.
    Deleted {
        channel: String,
        post: String,
    },
    /// The reactions of a post changed; the post is read again.
    Reactions {
        channel: String,
        post: String,
    },
    Typing {
        channel: String,
        user: String,
    },
    Presence {
        user: String,
        presence: Presence,
    },
    /// The channel was read on another device.
    Viewed {
        channel: String,
    },
    /// The read state of a channel changed on another device (marked unread); read it again.
    Unread {
        channel: String,
    },
}

pub fn parse_frame(text: &str) -> Option<Frame> {
    if text.len() > MAX_FRAME {
        return None;
    }
    serde_json::from_str(text).ok()
}

/// A value the server put into `data` as an object or, as it does for posts, as JSON text.
fn embedded<T: serde::de::DeserializeOwned>(data: &Value, key: &str) -> Option<T> {
    match data.get(key)? {
        Value::String(s) => serde_json::from_str(s).ok(),
        other => serde_json::from_value(other.clone()).ok(),
    }
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The meaning of a frame; what the account does not care about is nothing.
pub fn items(f: &Frame, own: &str) -> Vec<Item> {
    let d = &f.data;
    let channel = |post: &Post| {
        if post.channel_id.is_empty() {
            f.broadcast.channel_id.clone()
        } else {
            post.channel_id.clone()
        }
    };
    match f.event.as_str() {
        "hello" => vec![Item::Hello],
        "posted" => {
            let Some(mut post) = embedded::<Post>(d, "post") else {
                return Vec::new();
            };
            if !api::valid_id(&post.id) {
                return Vec::new();
            }
            post.channel_id = channel(&post);
            let mentions: Vec<String> = embedded(d, "mentions").unwrap_or_default();
            let mentions_me = mentions.iter().any(|m| m == own);
            vec![Item::Posted { post, mentions_me }]
        }
        "post_edited" => embedded::<Post>(d, "post")
            .filter(|p| api::valid_id(&p.id))
            .map(|mut p| {
                p.channel_id = channel(&p);
                Item::Edited(p)
            })
            .into_iter()
            .collect(),
        "post_deleted" => embedded::<Post>(d, "post")
            .filter(|p| api::valid_id(&p.id))
            .map(|p| Item::Deleted {
                channel: channel(&p),
                post: p.id,
            })
            .into_iter()
            .collect(),
        "reaction_added" | "reaction_removed" => embedded::<api::PostReaction>(d, "reaction")
            .filter(|r| api::valid_id(&r.post_id))
            .map(|r| Item::Reactions {
                channel: f.broadcast.channel_id.clone(),
                post: r.post_id,
            })
            .into_iter()
            .collect(),
        "typing" => {
            let user = text(d, "user_id");
            if user.is_empty() || user == own || f.broadcast.channel_id.is_empty() {
                Vec::new()
            } else {
                vec![Item::Typing {
                    channel: f.broadcast.channel_id.clone(),
                    user: user.to_string(),
                }]
            }
        }
        "status_change" => {
            let user = text(d, "user_id");
            if user.is_empty() {
                Vec::new()
            } else {
                vec![Item::Presence {
                    user: user.to_string(),
                    presence: api::presence_of(text(d, "status")),
                }]
            }
        }
        "channel_viewed" => {
            let c = text(d, "channel_id");
            if c.is_empty() {
                Vec::new()
            } else {
                vec![Item::Viewed {
                    channel: c.to_string(),
                }]
            }
        }
        // What the server sends when the account reads channels (one or more) on any device.
        "multiple_channels_viewed" => d
            .get("channel_times")
            .and_then(Value::as_object)
            .map_or_else(Vec::new, |times| {
                times
                    .keys()
                    .take(MAX_VIEWED)
                    .map(|c| Item::Viewed { channel: c.clone() })
                    .collect()
            }),
        "post_unread" => {
            let c = if f.broadcast.channel_id.is_empty() {
                text(d, "channel_id")
            } else {
                &f.broadcast.channel_id
            };
            if c.is_empty() {
                Vec::new()
            } else {
                vec![Item::Unread {
                    channel: c.to_string(),
                }]
            }
        }
        _ => Vec::new(),
    }
}

/// Anything the connection reads and writes.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub type Ws = WebSocketStream<Box<dyn Io>>;

fn net(text: &'static str) -> Error {
    Error::new(ErrorKind::Network, text)
}

async fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    let host = host.trim_matches(['[', ']']);
    let s = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| net("The server did not answer in time"))?
        .map_err(|_| net("The server could not be reached"))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// TLS over `stream`: what `whinchat-tls` offers (TLS 1.2 or 1.3, the system's trust store plus
/// the roots of the own CA setting). Returns the stream and what the handshake negotiated.
async fn tls(
    inner: &Inner,
    stream: Box<dyn Io>,
    host: &str,
) -> Result<(Box<dyn Io>, Option<whinchat_tls::Handshake>)> {
    // The roots of the test and those of the person's own CA setting (set by the host).
    let mut roots = inner.env.extra_roots.clone();
    roots.extend(whinchat_tls::netconf::extra_roots());
    let config = whinchat_tls::client_config(&roots)
        .map_err(|_| Error::new(ErrorKind::Service, "The TLS setup failed"))?;
    let name = tokio_rustls::rustls::pki_types::ServerName::try_from(
        host.trim_matches(['[', ']']).to_string(),
    )
    .map_err(|_| Error::new(ErrorKind::InvalidInput, "The server name is not valid"))?;
    let conn = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_rustls::TlsConnector::from(config).connect(name, stream),
    )
    .await
    .map_err(|_| net("The server did not answer in time"))?
    .map_err(|_| net("The secure connection to the server could not be made"))?;
    let hs = whinchat_tls::handshake_of(conn.get_ref().1);
    Ok((Box::new(conn), hs))
}

/// `CONNECT host:port` through a proxy; the stream is then the tunnel.
async fn tunnel(
    stream: &mut Box<dyn Io>,
    host: &str,
    port: u16,
    creds: Option<&(String, String)>,
) -> Result<()> {
    use base64::Engine as _;
    let target = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((u, p)) = creds {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
        req.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|_| net("The proxy could not be reached"))?;
    stream
        .flush()
        .await
        .map_err(|_| net("The proxy could not be reached"))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 {
            return Err(net("The proxy answered with too much text"));
        }
        let n = tokio::time::timeout(CONNECT_TIMEOUT, stream.read(&mut byte))
            .await
            .map_err(|_| net("The proxy did not answer in time"))?
            .map_err(|_| net("The proxy connection failed"))?;
        if n == 0 {
            return Err(net("The proxy closed the connection"));
        }
        head.push(byte[0]);
    }
    let line = head.split(|b| *b == b'\r').next().unwrap_or_default();
    let ok = std::str::from_utf8(line)
        .ok()
        .and_then(|l| l.split(' ').nth(1))
        .is_some_and(|code| code == "200");
    if ok {
        Ok(())
    } else {
        Err(net("The proxy refused the connection"))
    }
}

/// Opens the WebSocket of `server` for `session`. Every rule of a request holds here too: the
/// transport policy, the network settings (`require_proxy` included), TLS 1.2 at least and the
/// check of the key exchange.
pub async fn connect(inner: &Inner, session: &Session) -> Result<Ws> {
    let server: Server = inner.server()?;
    let policy = inner.policy();
    Inner::check_transport(&server, policy)?;
    let route = inner.check_route(&server)?;
    let host = server.host();
    let port = server.port();
    let mut stream: Box<dyn Io> = match &route {
        Route::Direct => Box::new(tcp(&host, port).await?),
        Route::Proxy(target) => {
            let (ph, pp) = target
                .host_port()
                .ok_or_else(|| net("The proxy setting is not usable"))?;
            let mut s: Box<dyn Io> = Box::new(tcp(&ph, pp).await?);
            if target.url.starts_with("https://") {
                s = tls(inner, s, &ph).await?.0;
            }
            let creds = target.credentials.clone().or_else(|| {
                proxy_credentials(&inner.env.net).and_then(|c| {
                    c.split_once(':')
                        .map(|(u, p)| (u.to_string(), p.to_string()))
                })
            });
            tunnel(&mut s, &host, port, creds.as_ref()).await?;
            s
        }
    };
    if server.is_https() {
        let (s, hs) = tls(inner, stream, &host).await?;
        stream = s;
        match hs {
            Some(h) => {
                let pq = h.post_quantum();
                lock(&inner.state).handshake = Some((
                    (host.trim_matches(['[', ']']).to_ascii_lowercase(), port),
                    h,
                ));
                if policy.require_quantum_safe && !pq {
                    return Err(Error::new(
                        ErrorKind::InsecureConnection,
                        "The connection to the server does not use post-quantum key exchange",
                    ));
                }
            }
            None if policy.require_quantum_safe => {
                return Err(Error::new(
                    ErrorKind::InsecureConnection,
                    "The key exchange with the server could not be checked",
                ));
            }
            None => {}
        }
    }
    let mut request = server
        .websocket_url()
        .into_client_request()
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "The server address is not valid"))?;
    let value = format!("Bearer {}", session.token.expose())
        .parse()
        .map_err(|_| Error::new(ErrorKind::Service, "The token cannot be sent"))?;
    request.headers_mut().insert("Authorization", value);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let (ws, _) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::client_async_with_config(request, stream, Some(config)),
    )
    .await
    .map_err(|_| net("The server did not answer in time"))?
    .map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(r) if r.status().as_u16() == 401 => Error::new(
            ErrorKind::SessionExpired,
            "The server does not accept the sign-in any more",
        ),
        _ => net("The WebSocket connection could not be made"),
    })?;
    inner.record(
        &server,
        "messages",
        whinchat_protocol::DataCategory::Messages,
        0,
        0,
    );
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(json: &str) -> Frame {
        parse_frame(json).unwrap()
    }

    #[test]
    fn a_posted_frame_has_the_post_and_the_mention_data() {
        let post = r#"{\"id\":\"p1xxxxxxxxxxxxxxxxxxxxxxxx\",\"channel_id\":\"c1\",\"user_id\":\"u2\",\"message\":\"hi\",\"create_at\":5}"#;
        let f = frame(&format!(
            r#"{{"event":"posted","data":{{"post":"{post}","mentions":"[\"u1\"]","sender_name":"@bob"}},"broadcast":{{"channel_id":"c1"}},"seq":3}}"#
        ));
        match &items(&f, "u1")[..] {
            [Item::Posted { post, mentions_me }] => {
                assert_eq!(
                    (post.id.as_str(), post.channel_id.as_str()),
                    ("p1xxxxxxxxxxxxxxxxxxxxxxxx", "c1")
                );
                assert!(mentions_me);
            }
            other => panic!("{other:?}"),
        }
        // Somebody else's mention is no mention of ours.
        assert!(matches!(
            &items(&f, "u9")[..],
            [Item::Posted {
                mentions_me: false,
                ..
            }]
        ));
    }

    #[test]
    fn the_other_events() {
        let one = |json: &str| items(&frame(json), "u1");
        assert_eq!(
            one(r#"{"event":"hello","data":{"server_version":"1"}}"#),
            [Item::Hello]
        );
        assert_eq!(
            one(
                r#"{"event":"typing","data":{"user_id":"u2","parent_id":""},"broadcast":{"channel_id":"c1"}}"#
            ),
            [Item::Typing {
                channel: "c1".into(),
                user: "u2".into()
            }]
        );
        // Our own typing on another device is nothing.
        assert!(
            one(r#"{"event":"typing","data":{"user_id":"u1"},"broadcast":{"channel_id":"c1"}}"#)
                .is_empty()
        );
        assert_eq!(
            one(r#"{"event":"status_change","data":{"user_id":"u2","status":"dnd"}}"#),
            [Item::Presence {
                user: "u2".into(),
                presence: Presence::DoNotDisturb
            }]
        );
        assert_eq!(
            one(r#"{"event":"channel_viewed","data":{"channel_id":"c1"}}"#),
            [Item::Viewed {
                channel: "c1".into()
            }]
        );
        // What a server of version 12 sends when a channel is read (seen against a real one).
        assert_eq!(
            one(
                r#"{"event":"multiple_channels_viewed","data":{"channel_times":{"c1":1797904013594}},"broadcast":{"user_id":"u1"}}"#
            ),
            [Item::Viewed {
                channel: "c1".into()
            }]
        );
        assert!(
            one(r#"{"event":"multiple_channels_viewed","data":{"channel_times":null}}"#).is_empty()
        );
        assert_eq!(
            one(
                r#"{"event":"reaction_added","data":{"reaction":"{\"user_id\":\"u2\",\"post_id\":\"p1xxxxxxxxxxxxxxxxxxxxxxxx\",\"emoji_name\":\"+1\"}"},"broadcast":{"channel_id":"c1"}}"#
            ),
            [Item::Reactions {
                channel: "c1".into(),
                post: "p1xxxxxxxxxxxxxxxxxxxxxxxx".into()
            }]
        );
        assert_eq!(
            one(
                r#"{"event":"post_deleted","data":{"post":"{\"id\":\"p1xxxxxxxxxxxxxxxxxxxxxxxx\",\"channel_id\":\"c1\"}"}}"#
            ),
            [Item::Deleted {
                channel: "c1".into(),
                post: "p1xxxxxxxxxxxxxxxxxxxxxxxx".into()
            }]
        );
    }

    #[test]
    fn posts_with_an_id_the_server_does_not_make_mean_nothing() {
        let long = "p".repeat(27);
        for id in ["p1", "P1XXXXXXXXXXXXXXXXXXXXXXXX", long.as_str()] {
            let post = format!(r#"{{\"id\":\"{id}\",\"channel_id\":\"c1\"}}"#);
            for event in ["posted", "post_edited", "post_deleted"] {
                let f = frame(&format!(
                    r#"{{"event":"{event}","data":{{"post":"{post}"}},"broadcast":{{"channel_id":"c1"}}}}"#
                ));
                assert!(items(&f, "u1").is_empty(), "{event} {id}");
            }
            let f = frame(&format!(
                r#"{{"event":"reaction_added","data":{{"reaction":"{{\"user_id\":\"u2\",\"post_id\":\"{id}\",\"emoji_name\":\"+1\"}}"}},"broadcast":{{"channel_id":"c1"}}}}"#
            ));
            assert!(items(&f, "u1").is_empty(), "reaction {id}");
        }
    }

    #[test]
    fn answers_unknown_events_and_garbage_mean_nothing() {
        let f = frame(r#"{"status":"OK","seq_reply":1}"#);
        assert!(items(&f, "u1").is_empty());
        assert!(items(&frame(r#"{"event":"plugin_enabled","data":{}}"#), "u1").is_empty());
        assert!(
            items(
                &frame(r#"{"event":"posted","data":{"post":"not json"}}"#),
                "u1"
            )
            .is_empty()
        );
        assert!(items(&frame(r#"{"event":"posted","data":{}}"#), "u1").is_empty());
        assert!(parse_frame("not json").is_none());
        assert!(parse_frame(&"x".repeat(MAX_FRAME + 1)).is_none());
    }
}
