//! Link previews on click.
//!
//! A link in a message shows no preview and causes no request until the person clicks
//! "Preview" on that link. One click is one preview of one link; there is no setting that
//! previews links by itself. The work is split on purpose:
//!
//! * **This process** fetches (`fetch`, which is `whinchat_plugin_net`'s open mode: https only,
//!   every hop resolved, checked for public addresses and pinned, size and time limits, no
//!   cookies, no credentials, no referrer, a generic agent) the head of the page and, if the
//!   page names one, a small picture. It reads none of it.
//! * **The decoder process** (`parse`; no network, no files, its own sandbox) gets the raw
//!   bytes and answers a title, a description, a site name and a small PNG.
//! * The strings are cleaned once more here before they reach the screen (no control or
//!   direction characters, capped), so a decoder that is compromised can still say only text.
//!
//! The address is first cleaned of tracking parameters (`target`). The host that is shown
//! before the click is the host of that address. A page may name a picture on another host;
//! that host is contacted too (and shows in the connection log, with every redirect hop).
//! A server-side preview that a backend delivers with a message (`capLinkPreviews`) is the
//! server's own data and is not handled here.

mod fetch;
mod parse;
mod target;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use whinchat_plugin_net::{Fail, Kind};
use whinchat_protocol::{DataCategory, TrafficRecord};

pub use fetch::{MockFetch, NetFetch, PageFetch};
#[cfg(unix)]
pub use parse::ProcessParser;
pub use parse::{NoParser, PreviewParser};
pub use target::Target;

use super::fsutil;

/// The key of the flow in the data sheet.
pub const FEATURE: &str = "link-previews";
/// The file of the master switch, in the configuration folder.
pub const SETTINGS_FILE: &str = "link-previews.json";

const MAX_FILE: u64 = 4 * 1024;
/// Previews kept in memory (the oldest finished one goes first); sign-out forgets them all.
const MAX_ENTRIES: usize = 64;
/// A picture bigger than this (as a PNG) is not shown.
const MAX_PICTURE_PNG: usize = 300 * 1024;
const MAX_TITLE: usize = 200;
const MAX_DESCRIPTION: usize = 500;
const MAX_SITE: usize = 100;
/// Previews that work at the same time.
const PARALLEL: usize = 2;

/// Why a preview failed (the key of the text is `preview-error-<key>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The page did not answer, or not as a page (status, certificate, time, type).
    Fetch,
    /// The name leads to an address that may not be contacted.
    Blocked,
    /// The address (or a redirect) breaks the rules.
    Address,
    /// Too many requests; try again in a minute.
    Limit,
    /// The proxy setting or the policy stops the connection (nothing was contacted).
    Proxy,
    /// The decoder is missing or stopped.
    Parser,
    /// The page has nothing to show.
    Empty,
}

impl Failure {
    pub fn key(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Blocked => "blocked",
            Self::Address => "address",
            Self::Limit => "limit",
            Self::Proxy => "proxy",
            Self::Parser => "parser",
            Self::Empty => "empty",
        }
    }

    fn of_fetch(f: Fail) -> Self {
        match f {
            Fail::Url => Self::Address,
            Fail::Blocked => Self::Blocked,
            Fail::Limit => Self::Limit,
            Fail::Proxy => Self::Proxy,
            Fail::TooLarge | Fail::Failed => Self::Fetch,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Done {
    title: Option<String>,
    description: Option<String>,
    site: Option<String>,
    /// A `data:image/png;base64,` address.
    image: Option<String>,
    /// The host of the page after redirects.
    host: String,
    image_host: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Loading,
    Done(Done),
    Failed(Failure),
}

#[derive(Default)]
struct Entries {
    map: HashMap<String, Entry>,
    /// Oldest first.
    order: VecDeque<String>,
}

impl Entries {
    fn set(&mut self, key: &str, entry: Entry) {
        if self.map.insert(key.to_string(), entry).is_none() {
            self.order.push_back(key.to_string());
        }
        while self.order.len() > MAX_ENTRIES {
            let Some(old) = self
                .order
                .iter()
                .position(|k| !matches!(self.map.get(k), Some(Entry::Loading)))
            else {
                break;
            };
            if let Some(k) = self.order.remove(old) {
                self.map.remove(&k);
            }
        }
    }

    fn remove(&mut self, key: &str) {
        self.map.remove(key);
        self.order.retain(|k| k != key);
    }
}

type TrafficSink = Arc<dyn Fn(TrafficRecord) + Send + Sync>;

struct Shared {
    fetch: Arc<dyn PageFetch>,
    parser: Arc<dyn PreviewParser>,
    settings: Option<PathBuf>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    enabled: AtomicBool,
    /// Grows with every change a binding must notice.
    revision: AtomicU64,
    /// Counts the wipes: a result that began before one is dropped.
    epoch: AtomicU64,
    entries: Mutex<Entries>,
    slots: tokio::sync::Semaphore,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The service: one per process.
pub struct LinkPreviews {
    shared: Arc<Shared>,
    rt: Handle,
}

/// What the service needs to start.
#[derive(Clone)]
pub struct LinkPreviewsConfig {
    /// `link-previews.json` (the master switch); `None` keeps the default (on) in memory.
    pub settings: Option<PathBuf>,
    pub fetch: Arc<dyn PageFetch>,
    pub parser: Arc<dyn PreviewParser>,
}

/// What the file holds: only the master switch. Missing or broken means on (a preview still
/// needs a click).
fn load_enabled(path: &Path) -> bool {
    fsutil::read_bounded(path, MAX_FILE)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("enabled").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// A line of plain text: no control or direction characters, spaces collapsed, at most `max`
/// characters (the decoder does the same; this is the second check).
pub(crate) fn plain(s: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if matches!(
            c,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
                | '\u{feff}' | '\u{061c}'
        ) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            space = space || (c.is_whitespace() && !out.is_empty());
            continue;
        }
        // The space before a character counts too: no more than `max`, no space at the end.
        if out.chars().count() + usize::from(space) >= max {
            break;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

impl LinkPreviews {
    pub fn start(
        rt: &Handle,
        config: LinkPreviewsConfig,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let enabled = config.settings.as_deref().is_none_or(load_enabled);
        Self {
            shared: Arc::new(Shared {
                fetch: config.fetch,
                parser: config.parser,
                settings: config.settings,
                on_change,
                enabled: AtomicBool::new(enabled),
                revision: AtomicU64::new(0),
                epoch: AtomicU64::new(0),
                entries: Mutex::new(Entries::default()),
                slots: tokio::sync::Semaphore::new(PARALLEL),
            }),
            rt: rt.clone(),
        }
    }

    /// Every request that reaches a server is a line of the connection log (host and sizes).
    pub fn on_traffic(&self, sink: TrafficSink) {
        self.shared.fetch.set_log(Arc::new(move |c| {
            let time_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            sink(TrafficRecord {
                time_ms,
                host: c.host,
                feature: FEATURE.to_string(),
                // The address comes out of a message: it is message content that leaves.
                category: DataCategory::Messages,
                bytes_out: c.bytes_out,
                bytes_in: c.bytes_in,
            });
        }));
    }

    pub fn enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Acquire)
    }

    /// Grows whenever a preview changed or the switch did.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }

    fn changed(&self) {
        Shared::changed(&self.shared);
    }

    /// The master switch (Settings > Privacy). Off forgets the previews that were made.
    pub fn set_enabled(&self, on: bool) {
        self.shared.enabled.store(on, Ordering::Release);
        if !on {
            self.forget_all();
        }
        if let Some(path) = &self.shared.settings {
            let text = format!("{}\n", json!({ "enabled": on }));
            let _ = fsutil::write_private_atomic(path, text.as_bytes());
        }
        self.changed();
    }

    /// Back to the defaults, in memory only (the local data was deleted, with the file).
    pub fn reset(&self) {
        self.forget_all();
        self.shared.enabled.store(true, Ordering::Release);
        self.changed();
    }

    /// The host that a click on "Preview" of `url` contacts first, or `""` when the address
    /// cannot be previewed.
    #[allow(clippy::unused_self)] // a method for symmetry with the other calls of the bridge
    pub fn host_of(&self, url: &str) -> String {
        Target::of(url).map_or_default(|t| t.host)
    }

    /// The person clicked "Preview" on `url`. Does nothing when previews are off, the address
    /// cannot be previewed, or a preview is already there or under way. A failed one is tried again.
    pub fn request(&self, url: &str) -> bool {
        if !self.enabled() {
            return false;
        }
        let Some(target) = Target::of(url) else {
            return false;
        };
        {
            let mut entries = lock(&self.shared.entries);
            if matches!(
                entries.map.get(&target.url),
                Some(Entry::Loading | Entry::Done(_))
            ) {
                return true;
            }
            entries.set(&target.url, Entry::Loading);
        }
        self.changed();
        let shared = self.shared.clone();
        let epoch = shared.epoch.load(Ordering::Acquire);
        self.rt.spawn(async move {
            let Ok(_slot) = shared.slots.acquire().await else {
                return;
            };
            let result = shared.build(&target).await;
            if shared.epoch.load(Ordering::Acquire) != epoch
                || !shared.enabled.load(Ordering::Acquire)
            {
                return;
            }
            let entry = match result {
                Ok(done) => Entry::Done(done),
                Err(f) => Entry::Failed(f),
            };
            lock(&shared.entries).set(&target.url, entry);
            Shared::changed(&shared);
        });
        true
    }

    /// Removes the preview of `url` (the person closed it).
    pub fn dismiss(&self, url: &str) {
        if let Some(t) = Target::of(url) {
            lock(&self.shared.entries).remove(&t.url);
            self.changed();
        }
    }

    /// Forgets every preview (sign-out, "Delete all local data", switch off).
    pub fn forget_all(&self) {
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        let mut entries = lock(&self.shared.entries);
        *entries = Entries::default();
        drop(entries);
        self.changed();
    }

    /// What QML shows for `url`: `{"state","host","error","title","description","site","image",
    /// "pageHost","imageHost"}`. `state` is `off` (previews are switched off), `none` (the address
    /// cannot be previewed), `idle`, `loading`, `done` or `failed`. `host` is the host a click
    /// contacts.
    pub fn state_json(&self, url: &str) -> String {
        if !self.enabled() {
            return json!({"state": "off", "host": ""}).to_string();
        }
        let Some(t) = Target::of(url) else {
            return json!({"state": "none", "host": ""}).to_string();
        };
        let entry = lock(&self.shared.entries).map.get(&t.url).cloned();
        let v = match entry {
            None => json!({"state": "idle", "host": t.host}),
            Some(Entry::Loading) => json!({"state": "loading", "host": t.host}),
            Some(Entry::Failed(f)) => {
                json!({"state": "failed", "host": t.host, "error": f.key()})
            }
            Some(Entry::Done(d)) => json!({
                "state": "done", "host": t.host,
                "title": d.title, "description": d.description, "site": d.site,
                "image": d.image, "pageHost": d.host, "imageHost": d.image_host,
            }),
        };
        v.to_string()
    }
}

impl Shared {
    fn changed(this: &Arc<Self>) {
        this.revision.fetch_add(1, Ordering::AcqRel);
        (this.on_change)();
    }

    /// Fetches and parses one preview. The text comes first; the picture is optional.
    async fn build(&self, target: &Target) -> Result<Done, Failure> {
        let page = self
            .fetch
            .get(&target.url, Kind::Page)
            .await
            .map_err(Failure::of_fetch)?;
        let parsed = self
            .parser
            .parse(&page.body, &[], &page.url)
            .await
            .map_err(|_| Failure::Parser)?;
        let p = parsed.preview;
        let mut done = Done {
            title: p.title.as_deref().and_then(|s| plain(s, MAX_TITLE)),
            description: p
                .description
                .as_deref()
                .and_then(|s| plain(s, MAX_DESCRIPTION)),
            site: p.site_name.as_deref().and_then(|s| plain(s, MAX_SITE)),
            host: page.host.clone(),
            ..Done::default()
        };
        // The picture: a second request (every hop checked again), then the decoder. Any
        // failure here leaves the text as it is.
        if let Some(image_url) = p.image_url.as_deref()
            && let Ok(pic) = self.fetch.get(image_url, Kind::Picture).await
            && let Ok(answer) = self.parser.parse(&[], &pic.body, &page.url).await
            && let Some(img) = answer.image.filter(|i| i.png.len() <= MAX_PICTURE_PNG)
        {
            done.image = Some(format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&img.png)
            ));
            done.image_host = pic.host;
        }
        if done.title.is_none() && done.description.is_none() && done.image.is_none() {
            return Err(Failure::Empty);
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests;
