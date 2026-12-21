//! The network side of a link preview: one GET of a page or a picture, in the interface process.
//! The real one is `whinchat_plugin_net::PluginHttp` in its open mode; the demo and the tests
//! use [`MockFetch`], which never touches a network.

use std::sync::Arc;

use whinchat_plugin_net::{Contact, Fail, Fetched, Kind, PluginHttp};
use whinchat_protocol::BoxFuture;

/// A line of the connection log: one request that reached a server (host only).
pub type LogFn = Arc<dyn Fn(Contact) + Send + Sync>;

/// The name of the requester in the rate limit and in the connection log.
pub const CLIENT: &str = "link-preview";

pub trait PageFetch: Send + Sync {
    /// One GET with the rules of `whinchat_plugin_net::open`: every hop is checked again.
    fn get<'a>(&'a self, url: &'a str, kind: Kind) -> BoxFuture<'a, Result<Fetched, Fail>>;

    /// Where the lines of the connection log go (set once).
    fn set_log(&self, _log: LogFn) {}
}

/// HTTPS, TLS 1.2 or newer, public addresses only, pinned, size and time limits, no cookies,
/// no referrer, a generic `User-Agent`.
pub struct NetFetch(PluginHttp);

impl NetFetch {
    pub fn new() -> Self {
        Self(PluginHttp::new())
    }
}

impl Default for NetFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl PageFetch for NetFetch {
    fn get<'a>(&'a self, url: &'a str, kind: Kind) -> BoxFuture<'a, Result<Fetched, Fail>> {
        Box::pin(async move { self.0.get_open(CLIENT, url.as_bytes(), kind).await })
    }

    fn set_log(&self, log: LogFn) {
        self.0.set_log(log);
    }
}

/// The demo's and the tests' fetch: answers a page for every `https://*.invalid/...` address
/// (a title, a description, a site name and a picture on the same host) and a small PNG for
/// `/preview.png`. Everything else is refused as if the network were off.
pub struct MockFetch {
    log: std::sync::OnceLock<LogFn>,
}

impl MockFetch {
    pub fn new() -> Self {
        Self {
            log: std::sync::OnceLock::new(),
        }
    }
}

impl Default for MockFetch {
    fn default() -> Self {
        Self::new()
    }
}

/// A 96 x 54 RGBA PNG (a gradient), uncompressed, made by hand so that no image library is
/// needed in this process.
fn demo_png() -> Vec<u8> {
    const W: u32 = 96;
    const H: u32 = 54;
    let mut raw = Vec::new();
    for y in 0..H {
        raw.push(0u8); // filter: none
        for x in 0..W {
            raw.extend([
                u8::try_from(40 + x * 120 / W).unwrap_or(255),
                u8::try_from(90 + y * 100 / H).unwrap_or(255),
                200,
                255,
            ]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        let len = u16::try_from(c.len()).unwrap_or(0);
        z.extend(len.to_le_bytes());
        z.extend((!len).to_le_bytes());
        z.extend(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend(u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend(W.to_be_bytes());
    ihdr.extend(H.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

impl PageFetch for MockFetch {
    fn get<'a>(&'a self, url: &'a str, kind: Kind) -> BoxFuture<'a, Result<Fetched, Fail>> {
        Box::pin(async move {
            let rest = url.strip_prefix("https://").ok_or(Fail::Url)?;
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            if !host.ends_with(".invalid") {
                return Err(Fail::Failed);
            }
            let body = match kind {
                Kind::Page if path.starts_with("down") => return Err(Fail::Failed),
                Kind::Page => format!(
                    "<html><head><title>{host}</title>\
                     <meta property=\"og:title\" content=\"A page worth reading\">\
                     <meta property=\"og:description\" content=\"A short summary of the page, \
                     written by its author.\">\
                     <meta property=\"og:site_name\" content=\"Example News\">\
                     <meta property=\"og:image\" content=\"/preview.png\"></head><body></body></html>"
                )
                .into_bytes(),
                Kind::Picture => demo_png(),
            };
            if let Some(log) = self.log.get() {
                log(Contact {
                    plugin: CLIENT.to_string(),
                    host: host.to_string(),
                    bytes_out: url.len() as u64,
                    bytes_in: body.len() as u64,
                });
            }
            Ok(Fetched {
                body,
                host: host.to_string(),
                url: url.to_string(),
            })
        })
    }

    fn set_log(&self, log: LogFn) {
        let _ = self.log.set(log);
    }
}
