// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! `OneDrive` and `SharePoint` requests made fast (TASK-0470): Graph `$batch`
//! in place of one GET per item, at most a few batches or requests in
//! flight at once, and debug-level timing lines.
//!
//! Timing lines go to the `ost_drive` target at debug level
//! (`RUST_LOG=warn,ost_drive=debug`) and name the operation and how many
//! rows it had, never a file name, an id or a token.

use crate::net::Capped as _;
use std::future::Future;
use std::time::Instant;

use futures::StreamExt;
use serde_json::{Value, json};

use super::client::TeamsClient;

/// The log target of the timing lines.
pub const TARGET: &str = "ost_drive";
/// Graph answers at most 20 requests per `$batch`.
pub const BATCH_SIZE: usize = 20;
/// Batches (or single requests) in flight at once: enough to hide the
/// round trips, few enough to stay clear of Graph's throttling (Teams'
/// own clients keep about this many).
pub const IN_FLIGHT: usize = 4;

/// A timing line: `op` (a fixed name such as "load:folder") took this
/// long since `started` and had `rows` rows.
pub fn timing(op: &str, started: Instant, rows: usize) {
    tracing::debug!(
        target: TARGET,
        op,
        rows,
        ms = started.elapsed().as_millis() as u64,
        "timing"
    );
}

/// Run `f` and log how long it took as `op`, with the rows `count` finds
/// in its answer.
pub async fn timed<T, F: Future<Output = T>>(op: &str, count: impl Fn(&T) -> usize, f: F) -> T {
    let started = Instant::now();
    let out = f.await;
    timing(op, started, count(&out));
    out
}

/// `f` over every item, at most `limit` at once, the answers in the
/// items' order.
pub async fn ordered<I, T, F, Fut>(items: Vec<I>, limit: usize, f: F) -> Vec<T>
where
    F: Fn(I) -> Fut,
    Fut: Future<Output = T>,
{
    futures::stream::iter(items.into_iter().map(f))
        .buffered(limit.max(1))
        .collect()
        .await
}

/// The `$batch` body for these GETs (Graph paths, each with its query),
/// ids "0".. in order.
pub fn batch_body(paths: &[String]) -> Value {
    json!({ "requests": paths.iter().enumerate().map(|(i, p)| json!({
        "id": i.to_string(),
        "method": "GET",
        "url": p,
    })).collect::<Vec<_>>() })
}

/// The answers of a `$batch` reply in the requests' order (`n` of them):
/// each 2xx answer's body, None for a failed one or one missing.
pub fn batch_answers(reply: &Value, n: usize) -> Vec<Option<Value>> {
    let mut out = vec![None; n];
    for r in reply["responses"].as_array().into_iter().flatten() {
        let Some(i) = r["id"].as_str().and_then(|i| i.parse::<usize>().ok()) else {
            continue;
        };
        let ok = r["status"]
            .as_u64()
            .is_some_and(|s| (200..300).contains(&s));
        if ok && i < n {
            out[i] = Some(r["body"].clone());
        }
    }
    out
}

/// GET each Graph path through `$batch`, 20 to a batch and a few batches
/// at once; the bodies in the paths' order (None where Graph failed).
pub async fn graph_gets(client: &TeamsClient, paths: &[String]) -> Vec<Option<Value>> {
    let chunks: Vec<Vec<String>> = paths.chunks(BATCH_SIZE).map(<[String]>::to_vec).collect();
    ordered(chunks, IN_FLIGHT, |chunk| async move {
        let n = chunk.len();
        match client.graph_post("/$batch", &batch_body(&chunk)).await {
            Ok(r) => batch_answers(&r.json_capped().await.unwrap_or_default(), n),
            Err(e) => {
                tracing::warn!("Graph batch: {e:#}");
                vec![None; n]
            }
        }
    })
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// Listings kept to show again at once, newest last (TASK-0470): a folder,
/// view or library opened before shows its last answer while the app asks
/// again, as Teams' `OneDrive` does, and the answer replaces it only when
/// the files differ.
pub struct Kept {
    cap: usize,
    entries: std::collections::VecDeque<(String, String, Instant)>,
    /// Bumped by every [`Kept::clear`]: a load started before a change
    /// keeps nothing ([`Kept::put_since`]).
    epoch: u64,
}

/// A kept listing younger than this is shown without asking again (a
/// prefetch on hover, or the same place asked twice in a row).
pub const KEPT_FRESH: std::time::Duration = std::time::Duration::from_secs(10);

/// A listing larger than this isn't kept (a huge folder costs more to
/// keep than to wait for).
pub const KEPT_MAX_BYTES: usize = 4 << 20;

impl Kept {
    pub const fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: std::collections::VecDeque::new(),
            epoch: 0,
        }
    }

    /// Where the kept listings stand: take it when a load starts, and hand
    /// it to [`Kept::put_since`] when the load is done.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// [`Kept::put`], unless the listings were forgotten since `epoch`
    /// (a change happened while the load ran, so its answer may be from
    /// before it).
    /// Whether it was kept.
    pub fn put_since(&mut self, epoch: u64, key: &str, text: &str) -> bool {
        if epoch != self.epoch {
            return false;
        }
        self.put(key, text);
        true
    }

    /// The listing kept for `key` (now the most recently used) and how
    /// old it is.
    pub fn get(&mut self, key: &str) -> Option<(String, std::time::Duration)> {
        let i = self.entries.iter().position(|(k, _, _)| k == key)?;
        let e = self.entries.remove(i)?;
        let got = (e.1.clone(), e.2.elapsed());
        self.entries.push_back(e);
        Some(got)
    }

    /// Keep `text` for `key`, dropping the least recently used beyond the
    /// cap.
    pub fn put(&mut self, key: &str, text: &str) {
        self.forget(key);
        if text.len() > KEPT_MAX_BYTES || self.cap == 0 {
            return;
        }
        self.entries
            .push_back((key.to_string(), text.to_string(), Instant::now()));
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
    }

    pub fn forget(&mut self, key: &str) {
        self.entries.retain(|(k, _, _)| k != key);
    }

    /// Forget them all (after a change, which other places may show).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.epoch += 1;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Kept listings on disk, so a fresh start shows the places you opened
/// last time at once, as Teams does (TASK-0511). One owner-only file per
/// listing in an owner-only folder (`private_fs`), named by a hash of its
/// key (the key holds the account, so accounts never share one); the
/// file starts with its key, so a hash collision reads as a miss. At most
/// `cap` files: the oldest go first.
pub struct DiskKept {
    dir: std::path::PathBuf,
    cap: usize,
    /// Bumped by [`DiskKept::clear`], under the same lock as every write:
    /// a write asked for before a clear (a sign-out) never lands after it.
    generation: std::sync::Mutex<u64>,
}

impl DiskKept {
    pub fn new(dir: std::path::PathBuf, cap: usize) -> Self {
        Self {
            dir,
            cap,
            generation: std::sync::Mutex::new(0),
        }
    }

    /// Where the store stands: take it when a write is decided, and hand
    /// it to [`DiskKept::put_at`].
    pub fn generation(&self) -> u64 {
        *self.generation.lock().unwrap()
    }

    /// [`DiskKept::put`], unless the store was cleared since `generation`.
    pub fn put_at(&self, generation: u64, key: &str, text: &str) {
        let now = self.generation.lock().unwrap();
        if *now == generation {
            self.write(key, text);
        }
    }

    fn path(&self, key: &str) -> std::path::PathBuf {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(key.as_bytes());
        let name: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(format!("{name}.json"))
    }

    /// The listing kept for `key` and how old it is.
    pub fn get(&self, key: &str) -> Option<(String, std::time::Duration)> {
        let path = self.path(key);
        let bytes = std::fs::read(&path).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let (stored, body) = text.split_once('\n')?;
        if stored != key {
            return None;
        }
        let age = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or(std::time::Duration::MAX);
        Some((body.to_string(), age))
    }

    /// Keep `text` for `key` (keys never hold a newline), then drop the
    /// oldest files beyond the cap.
    pub fn put(&self, key: &str, text: &str) {
        let _now = self.generation.lock().unwrap();
        self.write(key, text);
    }

    fn write(&self, key: &str, text: &str) {
        if key.contains('\n') || text.len() > KEPT_MAX_BYTES {
            return;
        }
        let body = format!("{key}\n{text}");
        if let Err(e) = crate::private_fs::write_private(&self.path(key), body.as_bytes()) {
            tracing::debug!(target: TARGET, "kept listing not written: {e}");
            return;
        }
        let mut files = self.files();
        if files.len() > self.cap {
            files.sort_by_key(|(_, t)| *t);
            for (p, _) in &files[..files.len() - self.cap] {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// Forget them all (after a change, or a sign-out).
    pub fn clear(&self) {
        let mut generation = self.generation.lock().unwrap();
        *generation += 1;
        for (p, _) in self.files() {
            let _ = std::fs::remove_file(p);
        }
    }

    fn files(&self) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
            .collect()
    }
}

/// The fields that word times relative to now ("3 minutes ago", "Mon",
/// the "new" mark): they change on their own, so a fresh answer that
/// differs only there shows the same files.
const RELATIVE_FIELDS: &[&str] = &[
    "modified_text",
    "modified_title",
    "time",
    "time_text",
    "shared_day",
    "is_new",
];

/// A listing's signature without its relative times: two answers with
/// the same signature show the same files.
pub fn signature(v: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    fn walk(v: &Value, h: &mut std::collections::hash_map::DefaultHasher) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    if RELATIVE_FIELDS.contains(&k.as_str()) {
                        continue;
                    }
                    k.hash(h);
                    walk(x, h);
                }
            }
            Value::Array(a) => {
                a.len().hash(h);
                for x in a {
                    walk(x, h);
                }
            }
            other => other.to_string().hash(h),
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    walk(v, &mut h);
    h.finish()
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_batch_names_each_request_by_its_place() {
        let b = batch_body(&["/users/a?$select=mail".into(), "/users/b".into()]);
        assert_eq!(b["requests"][0]["id"], "0");
        assert_eq!(b["requests"][1]["url"], "/users/b");
        assert_eq!(b["requests"][1]["method"], "GET");
    }

    #[test]
    fn answers_come_back_in_order_whatever_order_graph_sends() {
        let reply = json!({ "responses": [
            { "id": "2", "status": 200, "body": { "v": 2 } },
            { "id": "0", "status": 200, "body": { "v": 0 } },
            { "id": "1", "status": 404, "body": { "error": {} } },
            { "id": "9", "status": 200, "body": { "v": 9 } },
        ]});
        let a = batch_answers(&reply, 4);
        assert_eq!(a[0].as_ref().unwrap()["v"], 0);
        assert!(a[1].is_none(), "a failed answer is None");
        assert_eq!(a[2].as_ref().unwrap()["v"], 2);
        assert!(a[3].is_none(), "a missing answer is None");
    }

    #[tokio::test]
    async fn ordered_keeps_order_and_never_runs_more_than_the_limit() {
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let out = ordered((0..50).collect(), 4, |i: u64| {
            let (running, most) = (running.clone(), most.clone());
            async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                // Later items finish sooner: the order must still hold.
                tokio::time::sleep(std::time::Duration::from_millis(50 - i)).await;
                running.fetch_sub(1, Ordering::SeqCst);
                i * 2
            }
        })
        .await;
        assert_eq!(out, (0..50).map(|i| i * 2).collect::<Vec<_>>());
        assert_eq!(most.load(Ordering::SeqCst), 4, "four at once, no more");
    }

    #[test]
    fn kept_listings_drop_the_least_recently_used() {
        let mut k = Kept::new(2);
        let text = |k: &mut Kept, key: &str| k.get(key).map(|(t, _)| t);
        k.put("a", "A");
        k.put("b", "B");
        assert_eq!(text(&mut k, "a").as_deref(), Some("A"));
        // "b" is now the least recently used.
        k.put("c", "C");
        assert_eq!(text(&mut k, "b"), None);
        assert_eq!(text(&mut k, "a").as_deref(), Some("A"));
        assert_eq!(text(&mut k, "c").as_deref(), Some("C"));
        k.put("a", "A2");
        assert_eq!(text(&mut k, "a").as_deref(), Some("A2"));
        assert!(k.get("a").unwrap().1 < KEPT_FRESH, "just kept");
        assert_eq!(k.len(), 2);
        k.forget("a");
        assert_eq!(text(&mut k, "a"), None);
        k.put("big", &"x".repeat(KEPT_MAX_BYTES + 1));
        assert_eq!(text(&mut k, "big"), None, "too large to keep");
        // A load started before a change keeps nothing.
        let before = k.epoch();
        k.clear();
        k.put_since(before, "stale", "S");
        assert_eq!(text(&mut k, "stale"), None);
        let now = k.epoch();
        k.put_since(now, "fresh", "F");
        assert_eq!(text(&mut k, "fresh").as_deref(), Some("F"));
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ost-kept-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn disk_listings_round_trip_privately_per_key() {
        let dir = temp_dir("rt");
        let d = DiskKept::new(dir.join("listings"), 10);
        assert!(d.get("a").is_none());
        d.put(r#"["8:orgid:me","folder","",""]"#, r#"{"items":[1]}"#);
        let (text, age) = d.get(r#"["8:orgid:me","folder","",""]"#).unwrap();
        assert_eq!(text, r#"{"items":[1]}"#);
        assert!(age < std::time::Duration::from_secs(60));
        // Another account's key is another file.
        assert!(d.get(r#"["8:orgid:other","folder","",""]"#).is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir.join("listings")), 0o700);
            let file = d.files().pop().unwrap().0;
            assert_eq!(mode(&file), 0o600);
        }
        d.clear();
        assert!(d.get(r#"["8:orgid:me","folder","",""]"#).is_none());
        // A write decided before a clear (a sign-out) doesn't land after it.
        let before = d.generation();
        d.clear();
        d.put_at(before, "late", "L");
        assert!(d.get("late").is_none());
        d.put_at(d.generation(), "now", "N");
        assert_eq!(d.get("now").unwrap().0, "N");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_listings_keep_the_newest_up_to_the_cap() {
        let dir = temp_dir("cap");
        let d = DiskKept::new(dir.clone(), 3);
        for i in 0..5 {
            d.put(&format!("k{i}"), "x");
            // (Distinct modification times.)
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(d.files().len(), 3);
        assert!(d.get("k0").is_none() && d.get("k1").is_none());
        assert!(d.get("k4").is_some());
        // A key with a newline can't be kept (the file starts with it).
        d.put("a\nb", "x");
        assert!(d.get("a\nb").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signature_ignores_relative_times_but_not_the_files() {
        let a = json!({ "items": [{ "id": "1", "name": "a.txt", "modified": "2026-12-01T10:00:00Z", "modified_text": "3 minutes ago", "is_new": true }] });
        let later = json!({ "items": [{ "id": "1", "name": "a.txt", "modified": "2026-12-01T10:00:00Z", "modified_text": "4 minutes ago", "is_new": false }] });
        let renamed = json!({ "items": [{ "id": "1", "name": "b.txt", "modified": "2026-12-01T10:00:00Z", "modified_text": "4 minutes ago" }] });
        let more = json!({ "items": [{ "id": "1", "name": "a.txt", "modified": "2026-12-01T10:00:00Z" }, { "id": "2" }] });
        assert_eq!(signature(&a), signature(&later));
        assert_ne!(signature(&a), signature(&renamed));
        assert_ne!(signature(&a), signature(&more));
    }

    #[tokio::test]
    async fn fifty_requests_four_at_a_time_take_about_a_quarter_of_the_sequential_time() {
        let started = std::time::Instant::now();
        ordered((0..50).collect(), IN_FLIGHT, |_: u32| async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        })
        .await;
        // Sequential: 50 x 20 ms = 1 s. Four at once: 13 rounds, 260 ms.
        let ms = started.elapsed().as_millis();
        assert!((250..700).contains(&ms), "{ms} ms");
    }
}

#[cfg(test)]
#[path = "drive_speed_net_tests.rs"]
mod net_tests;
