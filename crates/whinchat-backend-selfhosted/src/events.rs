// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event stream. Talk has no push channel that a plain client can use,
//! so the stream is made of
//!
//! * one chat long poll (`lookIntoFuture=1&timeout=30`) per watched room
//!   (the most recently active ones) for new messages, and
//! * a refresh of the room list for the unread counts, run every few
//!   seconds and right after a message arrives.
//!
//! Failures are retried with exponential backoff; the state is announced as
//! `ConnectionState` events. A rejected sign-in ends the stream.
//! No typing or presence events: Talk delivers them over signaling only.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use whinchat_protocol::{ConnectionState, ConversationId, Error, ErrorKind, Event};

use crate::client::{Inner, NewStream, Session};
use crate::talk::last_message;

/// Rooms with a long poll of their own.
const WATCHED_ROOMS: usize = 10;

const UNKNOWN: u8 = 0;
const UP: u8 = 1;
const DOWN: u8 = 2;

/// What the tasks of one stream share.
#[derive(Clone)]
struct Shared {
    inner: Arc<Inner>,
    session: Session,
    generation: u64,
    tx: mpsc::UnboundedSender<Event>,
    stop: watch::Receiver<bool>,
    state: Arc<AtomicU8>,
    wake: Arc<Notify>,
}

impl Shared {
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

    /// Resolves when the stream is stopped or nobody reads it any more.
    async fn ended(&self) {
        let mut stop = self.stop.clone();
        tokio::select! {
            () = stopped(&mut stop) => {}
            () = self.tx.closed() => {}
        }
    }

    fn is_over(&self) -> bool {
        *self.stop.borrow() || self.tx.is_closed()
    }

    /// Sleeps; `true` when the stream ended meanwhile.
    async fn pause(&self, d: Duration) -> bool {
        tokio::select! {
            () = tokio::time::sleep(d) => self.is_over(),
            () = self.ended() => true,
        }
    }

    /// What to do with a failed request: `true` to give up on the stream.
    /// A rejected sign-in ends this stream only, not a newer one.
    async fn failed(&self, e: &Error, backoff: &mut Duration) -> bool {
        if e.needs_sign_in() {
            self.inner.stop_stream_of(self.generation);
            return true;
        }
        self.down();
        let over = self.pause(*backoff).await;
        *backoff = (*backoff * 2).min(self.inner.env.timing.backoff_max);
        over
    }
}

async fn stopped(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() || rx.changed().await.is_err() {
            return;
        }
    }
}

/// The room tasks of a stream; they end with it (also when the hub task is
/// cancelled).
#[derive(Default)]
struct Watchers(HashMap<String, JoinHandle<()>>);

impl Drop for Watchers {
    fn drop(&mut self) {
        for h in self.0.values() {
            h.abort();
        }
    }
}

/// Starts the tasks of a stream and returns its events.
pub fn spawn(
    inner: Arc<Inner>,
    session: Session,
    stream: NewStream,
) -> mpsc::UnboundedReceiver<Event> {
    let shared = Shared {
        inner,
        session,
        generation: stream.generation,
        tx: stream.tx,
        stop: stream.stop,
        state: Arc::new(AtomicU8::new(UNKNOWN)),
        wake: Arc::new(Notify::new()),
    };
    tokio::spawn(hub(shared));
    stream.rx
}

async fn hub(sh: Shared) {
    let t = sh.inner.env.timing.clone();
    let mut backoff = t.backoff_min;
    let mut unread: HashMap<String, u32> = HashMap::new();
    let mut watchers = Watchers::default();
    while !sh.is_over() {
        match sh.inner.rooms().await {
            Ok(mut rooms) => {
                sh.up();
                backoff = t.backoff_min;
                for r in &rooms {
                    let before = unread.insert(r.token.clone(), r.unread);
                    // The first sight of a room with nothing unread is no news.
                    if before != Some(r.unread) && (before.is_some() || r.unread > 0) {
                        let _ = sh.tx.send(Event::Unread {
                            conversation: ConversationId(r.token.clone()),
                            count: r.unread,
                        });
                    }
                }
                let _ = sh.inner.talk_caps().await;
                for e in sh.inner.ring_events(&rooms) {
                    let _ = sh.tx.send(e);
                }
                rooms.sort_by_key(|r| std::cmp::Reverse(r.last_activity));
                rooms.truncate(WATCHED_ROOMS);
                // Tasks that ended (room gone) are forgotten, rooms that left
                // the top are stopped, new ones started. A room that comes back
                // starts after its newest message; the unread count covers
                // what it missed.
                watchers.0.retain(|_, h| !h.is_finished());
                let top: HashSet<&str> = rooms.iter().map(|r| r.token.as_str()).collect();
                watchers.0.retain(|tok, h| {
                    let keep = top.contains(tok.as_str());
                    if !keep {
                        h.abort();
                    }
                    keep
                });
                for r in &rooms {
                    if !watchers.0.contains_key(&r.token) {
                        let last = last_message(r).map_or(0, |m| m.id);
                        let h = tokio::spawn(watch_room(sh.clone(), r.token.clone(), last));
                        watchers.0.insert(r.token.clone(), h);
                    }
                }
            }
            Err(e) => {
                if sh.failed(&e, &mut backoff).await {
                    break;
                }
                continue;
            }
        }
        tokio::select! {
            () = sh.wake.notified() => {}
            () = tokio::time::sleep(t.refresh) => {}
            () = sh.ended() => break,
        }
    }
    // Nobody reads the stream any more: let go of the traffic sink too.
    if !*sh.stop.borrow() {
        sh.inner.stop_stream_of(sh.generation);
    }
}

async fn watch_room(sh: Shared, token: String, mut last: i64) {
    let t = sh.inner.env.timing.clone();
    let mut backoff = t.backoff_min;
    while !sh.is_over() {
        let started = Instant::now();
        let res = tokio::select! {
            r = sh.inner.poll_room(&sh.session, &token, last) => r,
            () = sh.ended() => return,
        };
        match res {
            Ok((news, newest)) => {
                sh.up();
                backoff = t.backoff_min;
                last = newest;
                if !news.is_empty() {
                    for e in news {
                        let _ = sh.tx.send(e);
                    }
                    sh.wake.notify_one();
                }
            }
            // The room is gone or closed to the account: leave it.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => {
                return;
            }
            Err(e) => {
                if sh.failed(&e, &mut backoff).await {
                    return;
                }
                continue;
            }
        }
        // A server that answers at once must not be polled in a tight loop.
        if let Some(rest) = t.min_cycle.checked_sub(started.elapsed())
            && sh.pause(rest).await
        {
            return;
        }
    }
}
