// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event stream: the WebSocket of the server, kept up.
//!
//! * The connection is made as [`crate::ws::connect`] says; the server's `hello` says it is
//!   accepted, and only then is the stream `Connected`.
//! * A broken connection (an error, a close, nothing heard for `ws_idle`) is `Reconnecting`
//!   and made again after an exponential wait (with a little jitter), `backoff_min` to
//!   `backoff_max`. A rejected sign-in ends the stream.
//! * After every connection but the first, what happened meanwhile is read from the server
//!   (`resync`): the channel list (unread counts, new channels) and, for the channels that had
//!   a new post and for the most recently used ones, the posts changed since the last post
//!   seen (`?since=`: new, edited and deleted ones). A post that was already reported is not
//!   reported again (`emitted`), a post whose report failed is read again by the next resync:
//!   nothing is lost and nothing is shown twice.
//! * Typing arrives as a start only; it ends by itself after a few seconds, or with the
//!   person's next post.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use futures::StreamExt as _;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as Frame;
use whinchat_protocol::{
    AccountId, ConnectionState, ConversationId, DataCategory, Error, ErrorKind, Event, MessageId,
    Sender,
};

use crate::api::{self, Post, PostList};
use crate::client::{Inner, NewStream, Req, Session, lock, now_ms};
use crate::ws::{self, Item, Ws};

/// A typing notice ends after this long without another.
const TYPING_FOR: Duration = Duration::from_secs(6);
/// How many channels one resync reads posts of.
const RESYNC_CHANNELS: usize = 25;
/// How many post ids are remembered as reported.
const EMITTED_MAX: usize = 4096;

const UNKNOWN: u8 = 0;
const UP: u8 = 1;
const DOWN: u8 = 2;

enum Ended {
    Stopped,
    Lost,
    Auth,
}

struct Pump {
    inner: Arc<Inner>,
    session: Session,
    generation: u64,
    tx: mpsc::UnboundedSender<Event>,
    stop: watch::Receiver<bool>,
    state: AtomicU8,
    /// The first connection read the baseline.
    based: bool,
    /// Post id to the latest moment of it that was reported.
    emitted: HashMap<String, i64>,
    /// The latest moment of any post reported (server time).
    last_seen: i64,
    /// Channels a resync could not read, with the moment their own missed posts start: the next
    /// resync reads them again from there (at most `RESYNC_CHANNELS`).
    behind: HashMap<String, i64>,
    typing: Vec<(Instant, String, String)>,
}

/// Starts the pump for `stream` and returns the events.
pub fn spawn(
    inner: Arc<Inner>,
    session: Session,
    stream: NewStream,
) -> mpsc::UnboundedReceiver<Event> {
    let NewStream {
        generation,
        tx,
        rx,
        stop,
    } = stream;
    let pump = Pump {
        inner,
        session,
        generation,
        tx,
        stop,
        state: AtomicU8::new(UNKNOWN),
        based: false,
        emitted: HashMap::new(),
        last_seen: 0,
        behind: HashMap::new(),
        typing: Vec::new(),
    };
    tokio::spawn(pump.run());
    rx
}

/// The wait after a failure: doubles, up to the largest, with up to a fifth added.
fn next_wait(wait: Duration, max: Duration) -> Duration {
    let mut b = [0u8; 1];
    let _ = getrandom::fill(&mut b);
    let jitter = wait.mul_f64(f64::from(b[0]) / 255.0 * 0.2);
    (wait * 2).min(max) + jitter.min(max / 5)
}

impl Pump {
    fn up(&self) {
        if self.state.swap(UP, Ordering::SeqCst) != UP {
            let _ = self.tx.send(Event::Connection(ConnectionState::Connected));
        }
    }

    fn down(&self) {
        if self.state.swap(DOWN, Ordering::SeqCst) != DOWN {
            let _ = self
                .tx
                .send(Event::Connection(ConnectionState::Reconnecting));
        }
    }

    fn is_over(&self) -> bool {
        *self.stop.borrow() || self.tx.is_closed()
    }

    /// Resolves when the stream is stopped or nobody reads it any more.
    async fn ended(&self) {
        let mut stop = self.stop.clone();
        tokio::select! {
            () = async { while !*stop.borrow_and_update() && stop.changed().await.is_ok() {} } => {}
            () = self.tx.closed() => {}
        }
    }

    /// Sleeps; `true` when the stream ended meanwhile.
    async fn pause(&self, d: Duration) -> bool {
        tokio::select! {
            () = tokio::time::sleep(d) => self.is_over(),
            () = self.ended() => true,
        }
    }

    async fn run(mut self) {
        let timing = self.inner.env.timing.clone();
        let mut wait = timing.backoff_min;
        loop {
            if self.is_over() {
                break;
            }
            match ws::connect(&self.inner, &self.session).await {
                Ok(socket) => match self.serve(socket, &mut wait).await {
                    Ended::Stopped => break,
                    Ended::Auth => {
                        self.down();
                        self.inner.stop_stream_of(self.generation);
                        break;
                    }
                    Ended::Lost => {}
                },
                Err(e) if e.kind() == ErrorKind::SessionExpired => {
                    self.down();
                    self.inner.stop_stream_of(self.generation);
                    break;
                }
                Err(_) => {}
            }
            self.down();
            if self.pause(wait).await {
                break;
            }
            wait = next_wait(wait, timing.backoff_max);
        }
    }

    /// Reads one connection until it ends.
    async fn serve(&mut self, mut socket: Ws, wait: &mut Duration) -> Ended {
        let idle = self.inner.env.timing.ws_idle;
        loop {
            let expiry = self.typing.iter().map(|t| t.0).min();
            let frame = tokio::select! {
                () = self.ended() => {
                    let _ = socket.close(None).await;
                    return Ended::Stopped;
                }
                () = async {
                    match expiry {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.typing_ends();
                    continue;
                }
                got = tokio::time::timeout(idle, socket.next()) => got,
            };
            let Ok(Some(Ok(frame))) = frame else {
                return Ended::Lost;
            };
            match frame {
                Frame::Text(text) => {
                    let Some(f) = ws::parse_frame(text.as_str()) else {
                        continue;
                    };
                    for item in ws::items(&f, &self.session.user_id) {
                        let hello = item == Item::Hello;
                        match self.handle(item).await {
                            Ok(()) => {}
                            Err(e) if e.kind() == ErrorKind::SessionExpired => return Ended::Auth,
                            // The post it was about is read again by the resync of the next
                            // connection (the last post seen did not move).
                            Err(_) => return Ended::Lost,
                        }
                        if hello {
                            *wait = self.inner.env.timing.backoff_min;
                        }
                    }
                }
                Frame::Ping(_) => {
                    // (The pong is queued by the library; it goes out with this flush.)
                    if futures::SinkExt::flush(&mut socket).await.is_err() {
                        return Ended::Lost;
                    }
                }
                Frame::Close(_) => return Ended::Lost,
                _ => {}
            }
        }
    }

    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    fn typing_ends(&mut self) {
        let now = Instant::now();
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.typing)
            .into_iter()
            .partition(|t| t.0 <= now);
        self.typing = keep;
        for (_, channel, user) in done {
            self.typing_event(&channel, &user, false);
        }
    }

    fn typing_event(&self, channel: &str, user: &str, active: bool) {
        let name = lock(&self.inner.state)
            .cache
            .names
            .get(user)
            .cloned()
            .unwrap_or_default();
        self.send(Event::Typing {
            conversation: ConversationId(channel.to_string()),
            sender: Sender {
                id: Some(AccountId(user.to_string())),
                name,
            },
            active,
        });
    }

    async fn handle(&mut self, item: Item) -> Result<(), Error> {
        match item {
            Item::Hello => {
                self.up();
                if self.based {
                    self.resync().await?;
                } else {
                    self.baseline().await?;
                    self.based = true;
                }
            }
            Item::Posted { post, mentions_me } => {
                // The author is not typing any more.
                if let Some(i) = self
                    .typing
                    .iter()
                    .position(|t| t.1 == post.channel_id && t.2 == post.user_id)
                {
                    self.typing.remove(i);
                    self.typing_event(&post.channel_id, &post.user_id, false);
                }
                self.report(post.clone(), Kind::Fresh, mentions_me).await?;
                self.count_unread(&post).await?;
            }
            Item::Edited(post) => {
                self.report(post.clone(), Kind::Edited, false).await?;
                self.pin_check(&post).await?;
            }
            Item::Deleted { channel, post } => {
                self.remember(&post, i64::MAX);
                self.send(Event::MessageDeleted {
                    conversation: ConversationId(channel),
                    message: MessageId(post),
                });
            }
            Item::Reactions { channel, post } => match self.inner.post(&post).await {
                Ok(p) => {
                    let list = p.metadata.map_or_else(Vec::new, |m| m.reactions);
                    self.send(Event::ReactionsChanged {
                        conversation: ConversationId(if p.channel_id.is_empty() {
                            channel
                        } else {
                            p.channel_id
                        }),
                        message: MessageId(post),
                        reactions: api::reactions_from(&list, &self.session.user_id),
                    });
                }
                // The post is gone again: nothing to show.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            },
            Item::Typing { channel, user } => {
                self.inner.ensure_users(std::slice::from_ref(&user)).await?;
                self.typing.retain(|t| !(t.1 == channel && t.2 == user));
                self.typing
                    .push((Instant::now() + TYPING_FOR, channel.clone(), user.clone()));
                self.typing_event(&channel, &user, true);
            }
            Item::Presence { user, presence } => {
                self.send(Event::Presence {
                    account: AccountId(user),
                    presence,
                });
            }
            Item::Viewed { channel } => {
                if let Some(c) = lock(&self.inner.state).cache.channels.get_mut(&channel) {
                    c.unread = 0;
                }
                self.send(Event::Unread {
                    conversation: ConversationId(channel),
                    count: 0,
                });
            }
            Item::Unread { channel } => {
                let count = match self.inner.channel_state(&channel).await {
                    Ok((count, _)) => count,
                    Err(e) if gone(&e) => return Ok(()),
                    Err(e) => return Err(e),
                };
                self.send(Event::Unread {
                    conversation: ConversationId(channel),
                    count,
                });
            }
        }
        Ok(())
    }

    /// A pin or an unpin shows as an edit of the post: when the channel's pins are known, the
    /// new list is reported.
    async fn pin_check(&mut self, post: &Post) -> Result<(), Error> {
        let known = lock(&self.inner.state)
            .cache
            .pins
            .get(&post.channel_id)
            .cloned();
        let Some(mut ids) = known else { return Ok(()) };
        let has = ids.contains(&post.id);
        if has == post.is_pinned {
            return Ok(());
        }
        if post.is_pinned {
            ids.push(post.id.clone());
        } else {
            ids.retain(|i| *i != post.id);
        }
        lock(&self.inner.state)
            .cache
            .pins
            .insert(post.channel_id.clone(), ids.clone());
        self.send(Event::PinsChanged {
            conversation: ConversationId(post.channel_id.clone()),
            pinned: ids.into_iter().map(MessageId).collect(),
        });
        Ok(())
    }

    /// The unread count after somebody else's post.
    async fn count_unread(&mut self, post: &Post) -> Result<(), Error> {
        if post.user_id == self.session.user_id || post.delete_at > 0 {
            return Ok(());
        }
        let known = {
            let mut st = lock(&self.inner.state);
            st.cache.channels.get_mut(&post.channel_id).map(|c| {
                // A post that is not newer than the channel list the cache comes from is in
                // that list's count already (the post raced the first read or a resync, or
                // the server sent it twice). shortcut: two posts in the same millisecond
                // count once; Mattermost stamps posts in milliseconds, so it is rare.
                if post.create_at > c.last_post_at {
                    c.unread += 1;
                    c.last_post_at = post.create_at;
                }
                c.unread
            })
        };
        let count = match known {
            Some(n) => n,
            None => match self.inner.channel_state(&post.channel_id).await {
                Ok((n, _)) => n,
                // The account was taken out of the channel again: nothing to count.
                Err(e) if gone(&e) => return Ok(()),
                Err(e) => return Err(e),
            },
        };
        self.send(Event::Unread {
            conversation: ConversationId(post.channel_id.clone()),
            count,
        });
        Ok(())
    }

    /// Reports a post as a message, an edited message or a deleted one, once.
    async fn report(&mut self, post: Post, kind: Kind, mentions_me: bool) -> Result<(), Error> {
        let touched = post.touched_at();
        if self
            .emitted
            .get(&post.id)
            .is_some_and(|seen| *seen >= touched)
        {
            return Ok(());
        }
        let before = self.emitted.get(&post.id).copied();
        if post.delete_at > 0 {
            self.remember(&post.id, i64::MAX);
            self.last_seen = self.last_seen.max(touched);
            self.send(Event::MessageDeleted {
                conversation: ConversationId(post.channel_id),
                message: MessageId(post.id),
            });
            return Ok(());
        }
        self.inner
            .ensure_users(std::slice::from_ref(&post.user_id))
            .await?;
        let names = self.inner.names();
        let lookup = |id: &str| names.display.get(id).cloned();
        let ctx = names.ctx(&self.session.user_id, &lookup);
        let message = api::message_from(&post, &ctx, mentions_me);
        let event = match kind {
            Kind::Edited => Event::MessageEdited(message),
            Kind::Fresh if before.is_none() => Event::Message(message),
            Kind::Fresh => Event::MessageEdited(message),
        };
        self.remember(&post.id, touched);
        self.last_seen = self.last_seen.max(touched);
        self.send(event);
        Ok(())
    }

    fn remember(&mut self, id: &str, at: i64) {
        if self.emitted.len() >= EMITTED_MAX {
            // The oldest half goes.
            let mut v: Vec<(String, i64)> = self.emitted.drain().collect();
            v.sort_by_key(|(_, t)| *t);
            self.emitted = v.split_off(v.len() / 2).into_iter().collect();
        }
        self.emitted.insert(id.to_string(), at);
    }

    /// The first connection: reads the channels, which the events compare their unread counts
    /// with, and takes the latest post as the point a later resync starts from.
    async fn baseline(&mut self) -> Result<(), Error> {
        self.inner.conversations(&self.session, usize::MAX).await?;
        let latest = lock(&self.inner.state)
            .cache
            .channels
            .values()
            .map(|c| c.last_post_at)
            .max()
            .unwrap_or(0);
        self.last_seen = self
            .last_seen
            .max(if latest > 0 { latest } else { now_ms() });
        Ok(())
    }

    /// What happened while the connection was down.
    async fn resync(&mut self) -> Result<(), Error> {
        let before = lock(&self.inner.state).cache.channels.clone();
        let since = self.last_seen;
        self.inner.conversations(&self.session, usize::MAX).await?;
        let after = lock(&self.inner.state).cache.channels.clone();
        for (id, info) in &after {
            if before.get(id).is_none_or(|b| b.unread != info.unread) {
                self.send(Event::Unread {
                    conversation: ConversationId(id.clone()),
                    count: info.unread,
                });
            }
        }
        // Channels with a new post first, then the ones used last (an edit or a deletion
        // does not move `last_post_at`).
        let mut order: Vec<(&String, i64)> =
            after.iter().map(|(id, c)| (id, c.last_post_at)).collect();
        order.sort_by_key(|a| std::cmp::Reverse(a.1));
        let mut wanted: Vec<String> = order
            .iter()
            .enumerate()
            .filter(|(i, (_, at))| *at >= since || *i < RESYNC_CHANNELS / 2)
            .take(RESYNC_CHANNELS)
            .map(|(_, (id, _))| (*id).clone())
            .collect();
        // The channels an earlier resync could not read come along in any case.
        let behind: Vec<String> = self
            .behind
            .keys()
            .filter(|c| !wanted.contains(c))
            .cloned()
            .collect();
        wanted.extend(behind);
        for channel in wanted {
            let since = self.behind.get(&channel).map_or(since, |b| (*b).min(since));
            let list: PostList = match self
                .inner
                .fetch(
                    Req::get(
                        &format!("/channels/{channel}/posts"),
                        "messages",
                        DataCategory::Messages,
                    )
                    .query("since", (since - 1).max(0)),
                )
                .await
            {
                Ok(list) => list,
                // A channel that is gone or closed to the account must not stop the others.
                Err(e) if gone(&e) => {
                    self.behind.remove(&channel);
                    continue;
                }
                // Nor one whose answer is too large or not understood (it would stop every later
                // resync); the next resync tries it again from the same moment.
                Err(e) if e.kind() == ErrorKind::Service => {
                    if self.behind.len() < RESYNC_CHANNELS || self.behind.contains_key(&channel) {
                        self.behind.entry(channel).or_insert(since);
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            for post in list.oldest_first().into_iter().cloned() {
                if !api::valid_id(&post.id) {
                    continue;
                }
                let kind = if self.emitted.contains_key(&post.id) || post.create_at <= since {
                    Kind::Edited
                } else {
                    Kind::Fresh
                };
                self.report(post, kind, false).await?;
            }
            self.behind.remove(&channel);
        }
        Ok(())
    }
}

/// The channel is gone or closed to the account.
fn gone(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A new post.
    Fresh,
    /// A change of a post that existed.
    Edited,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_to_the_largest_and_never_goes_below_it() {
        let max = Duration::from_secs(60);
        let mut w = Duration::from_secs(1);
        for _ in 0..12 {
            let n = next_wait(w, max);
            assert!(n >= (w * 2).min(max) && n <= max + max / 5, "{w:?} {n:?}");
            w = n.min(max);
        }
        assert!(w >= Duration::from_secs(50));
    }

    #[tokio::test]
    async fn deletions_without_new_posts_keep_the_reported_ids_bounded() {
        let m = crate::mock::Mock::http().await;
        let b = crate::tests::signed_in(&m);
        let NewStream { tx, rx, stop, .. } = b.inner.start_stream();
        let mut pump = Pump {
            inner: b.inner.clone(),
            session: Session {
                user_id: crate::tests::me(),
                display_name: String::new(),
                token: crate::secret::Secret::new("t"),
                personal: false,
            },
            generation: 0,
            tx,
            stop,
            state: AtomicU8::new(UNKNOWN),
            based: true,
            emitted: HashMap::new(),
            last_seen: 0,
            behind: HashMap::new(),
            typing: Vec::new(),
        };
        for i in 0..EMITTED_MAX + 1000 {
            let item = Item::Deleted {
                channel: crate::tests::town(),
                post: format!("{i:026}"),
            };
            assert!(pump.handle(item).await.is_ok());
        }
        assert!(pump.emitted.len() <= EMITTED_MAX, "{}", pump.emitted.len());
        drop(rx);
    }
}
