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
use whinchat_protocol::{ConnectionState, ConversationId, Error, ErrorKind, Event};

use crate::client::{Inner, Session};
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

    /// Sleeps; `true` when the stream was stopped meanwhile.
    async fn pause(&self, d: Duration) -> bool {
        let mut stop = self.stop.clone();
        tokio::select! {
            () = tokio::time::sleep(d) => *stop.borrow(),
            () = stopped(&mut stop) => true,
        }
    }

    fn stopped(&self) -> bool {
        *self.stop.borrow()
    }

    /// What to do with a failed request: `true` to give up on the stream.
    async fn failed(&self, e: &Error, backoff: &mut Duration) -> bool {
        if e.needs_sign_in() {
            self.inner.stop_stream();
            return true;
        }
        self.down();
        let stopped = self.pause(*backoff).await;
        *backoff = (*backoff * 2).min(self.inner.env.timing.backoff_max);
        stopped
    }
}

async fn stopped(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() || rx.changed().await.is_err() {
            return;
        }
    }
}

/// Starts the tasks of a stream.
pub fn spawn(
    inner: Arc<Inner>,
    session: Session,
    tx: mpsc::UnboundedSender<Event>,
    stop: watch::Receiver<bool>,
) {
    let shared = Shared {
        inner,
        session,
        tx,
        stop,
        state: Arc::new(AtomicU8::new(UNKNOWN)),
        wake: Arc::new(Notify::new()),
    };
    tokio::spawn(hub(shared));
}

async fn hub(sh: Shared) {
    let t = sh.inner.env.timing.clone();
    let mut backoff = t.backoff_min;
    let mut unread: HashMap<String, u32> = HashMap::new();
    let mut watching: HashSet<String> = HashSet::new();
    while !sh.stopped() {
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
                rooms.sort_by_key(|r| std::cmp::Reverse(r.last_activity));
                for r in rooms.iter().take(WATCHED_ROOMS) {
                    if watching.insert(r.token.clone()) {
                        let last = last_message(r).map_or(0, |m| m.id);
                        tokio::spawn(watch_room(sh.clone(), r.token.clone(), last));
                    }
                }
            }
            Err(e) => {
                if sh.failed(&e, &mut backoff).await {
                    return;
                }
                continue;
            }
        }
        let mut stop = sh.stop.clone();
        tokio::select! {
            () = sh.wake.notified() => {}
            () = tokio::time::sleep(t.refresh) => {}
            () = stopped(&mut stop) => return,
        }
    }
}

async fn watch_room(sh: Shared, token: String, mut last: i64) {
    let t = sh.inner.env.timing.clone();
    let mut backoff = t.backoff_min;
    while !sh.stopped() {
        let started = Instant::now();
        let mut stop = sh.stop.clone();
        let res = tokio::select! {
            r = sh.inner.poll_room(&sh.session, &token, last) => r,
            () = stopped(&mut stop) => return,
        };
        match res {
            Ok((messages, newest)) => {
                sh.up();
                backoff = t.backoff_min;
                last = newest;
                if !messages.is_empty() {
                    for m in messages {
                        let _ = sh.tx.send(Event::Message(m));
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
