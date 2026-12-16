// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The local log of outgoing connections: a small bounded ring of the most
//! recent [`TrafficRecord`]s, and a channel that delivers new ones live.
//!
//! A record names the time, the host, the feature and category the host
//! belongs to (from the data sheet) and the bytes sent and received. It
//! never holds a URL, a query or any content.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::broadcast;
use whinchat_protocol::TrafficRecord;

/// How many records the ring keeps; older ones fall out.
pub const RING_SIZE: usize = 256;

struct Inner {
    ring: Mutex<VecDeque<TrafficRecord>>,
    live: broadcast::Sender<TrafficRecord>,
}

/// The traffic log of one account (or one instance). A clone shares it.
#[derive(Clone)]
pub struct TrafficLog(Arc<Inner>);

impl Default for TrafficLog {
    fn default() -> Self {
        Self::new()
    }
}

impl TrafficLog {
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(Inner {
            ring: Mutex::new(VecDeque::with_capacity(RING_SIZE)),
            live: broadcast::channel(RING_SIZE).0,
        }))
    }

    /// Keeps `record` in the ring and hands it to the live subscribers.
    pub fn push(&self, record: TrafficRecord) {
        let mut ring = self.0.ring.lock().unwrap_or_else(PoisonError::into_inner);
        if ring.len() == RING_SIZE {
            ring.pop_front();
        }
        ring.push_back(record.clone());
        // (Sent while the ring is locked, so `subscribe` can't miss or
        // repeat a record.) No subscriber is not an error.
        let _ = self.0.live.send(record);
    }

    /// The records in the ring, oldest first.
    #[must_use]
    pub fn recent(&self) -> Vec<TrafficRecord> {
        self.0
            .ring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// The records in the ring now, and a receiver for every later one.
    #[must_use]
    pub fn subscribe(&self) -> (Vec<TrafficRecord>, broadcast::Receiver<TrafficRecord>) {
        let ring = self.0.ring.lock().unwrap_or_else(PoisonError::into_inner);
        (ring.iter().cloned().collect(), self.0.live.subscribe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::DataCategory;

    fn record(n: u64) -> TrafficRecord {
        TrafficRecord {
            time_ms: n as i64,
            host: "h.example.invalid".into(),
            feature: "messages".into(),
            category: DataCategory::Messages,
            bytes_out: n,
            bytes_in: 0,
        }
    }

    #[test]
    fn the_ring_is_bounded_and_keeps_the_newest() {
        let log = TrafficLog::new();
        for n in 0..(RING_SIZE as u64 + 10) {
            log.push(record(n));
        }
        let r = log.recent();
        assert_eq!(r.len(), RING_SIZE);
        assert_eq!(r[0].bytes_out, 10);
        assert_eq!(r[RING_SIZE - 1].bytes_out, RING_SIZE as u64 + 9);
    }

    #[tokio::test]
    async fn a_late_subscriber_gets_the_recent_ones_then_the_live_ones() {
        let log = TrafficLog::new();
        log.push(record(1));
        let (old, mut rx) = log.subscribe();
        assert_eq!(old, vec![record(1)]);
        log.push(record(2));
        assert_eq!(rx.recv().await.unwrap(), record(2));
    }
}
