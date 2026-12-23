use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use serde_json::Value;
use whinchat_ipc::decoder::{DecodedImage, ImageFormat, LinkPreview, ParsedPreview};
use whinchat_plugin_net::Fetched;
use whinchat_protocol::BoxFuture;

use super::parse::ParseError;
use super::*;

type Answer = Box<dyn Fn(&str, Kind) -> Result<Fetched, Fail> + Send + Sync>;

/// Records what was asked and answers from a closure.
struct Fake {
    asked: Mutex<Vec<(String, Kind)>>,
    answer: Answer,
}

impl Fake {
    fn new(
        answer: impl Fn(&str, Kind) -> Result<Fetched, Fail> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
            answer: Box::new(answer),
        })
    }

    fn asked(&self) -> Vec<(String, Kind)> {
        lock(&self.asked).clone()
    }
}

impl PageFetch for Fake {
    fn get<'a>(&'a self, url: &'a str, kind: Kind) -> BoxFuture<'a, Result<Fetched, Fail>> {
        lock(&self.asked).push((url.to_string(), kind));
        let r = (self.answer)(url, kind);
        Box::pin(async move { r })
    }
}

fn page(url: &str, body: &[u8]) -> Result<Fetched, Fail> {
    let host = url
        .strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .unwrap_or_default()
        .to_string();
    Ok(Fetched {
        body: body.to_vec(),
        host,
        url: url.to_string(),
    })
}

struct Parser {
    calls: AtomicUsize,
    preview: Mutex<LinkPreview>,
    png_len: usize,
}

impl Parser {
    fn new(preview: LinkPreview, png_len: usize) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            preview: Mutex::new(preview),
            png_len,
        })
    }
}

impl PreviewParser for Parser {
    fn parse<'a>(
        &'a self,
        html: &'a [u8],
        image: &'a [u8],
        _base: &'a str,
    ) -> BoxFuture<'a, Result<ParsedPreview, ParseError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let out = if image.is_empty() {
            ParsedPreview {
                preview: {
                    assert!(!html.is_empty());
                    lock(&self.preview).clone()
                },
                ..ParsedPreview::default()
            }
        } else {
            ParsedPreview {
                image: Some(DecodedImage {
                    format: ImageFormat::Png,
                    source_width: 10,
                    source_height: 10,
                    width: 10,
                    height: 10,
                    png: vec![7; self.png_len],
                }),
                ..ParsedPreview::default()
            }
        };
        Box::pin(async move { Ok(out) })
    }
}

fn text_preview() -> LinkPreview {
    LinkPreview {
        title: Some("Title".into()),
        description: Some("Text".into()),
        site_name: Some("Site".into()),
        image_url: Some("https://img.example.com/p.png".into()),
    }
}

fn service(
    fetch: Arc<dyn PageFetch>,
    parser: Arc<dyn PreviewParser>,
    settings: Option<PathBuf>,
) -> (LinkPreviews, tokio::runtime::Runtime, Arc<AtomicUsize>) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let changes = Arc::new(AtomicUsize::new(0));
    let c = changes.clone();
    let s = LinkPreviews::start(
        rt.handle(),
        LinkPreviewsConfig {
            settings,
            fetch,
            parser,
        },
        Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }),
    );
    (s, rt, changes)
}

fn state(s: &LinkPreviews, url: &str) -> Value {
    serde_json::from_str(&s.state_json(url)).unwrap()
}

/// Polls until the preview is no longer loading.
fn settle(s: &LinkPreviews, url: &str) -> Value {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let v = state(s, url);
        if v["state"] != "loading" {
            return v;
        }
        assert!(std::time::Instant::now() < end, "still loading");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const LINK: &str = "https://News.Example.com/story?id=3&utm_source=feed&fbclid=zz#top";

fn ok_fetch() -> Arc<Fake> {
    Fake::new(|url, kind| match kind {
        Kind::Page => page(url, b"<title>x</title>"),
        Kind::Picture => page(url, b"\x89PNG"),
    })
}

#[test]
fn nothing_is_fetched_before_the_click() {
    let (fetch, parser) = (ok_fetch(), Parser::new(text_preview(), 100));
    let (s, _rt, _) = service(fetch.clone(), parser.clone(), None);
    // Showing the state, asking for the host and a thousand redraws touch no network.
    for _ in 0..1000 {
        let v = state(&s, LINK);
        assert_eq!(v["state"], "idle");
        assert_eq!(v["host"], "news.example.com");
    }
    assert_eq!(s.host_of(LINK), "news.example.com");
    assert!(fetch.asked().is_empty());
    assert_eq!(parser.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_click_fetches_the_cleaned_address_and_shows_the_result() {
    let (fetch, parser) = (ok_fetch(), Parser::new(text_preview(), 100));
    let (s, _rt, changes) = service(fetch.clone(), parser, None);
    assert!(s.request(LINK));
    // The fetch runs on another thread and may already be done.
    let first = state(&s, LINK)["state"].clone();
    assert!(first == "loading" || first == "done", "{first}");
    let v = settle(&s, LINK);
    assert_eq!(v["state"], "done", "{v}");
    assert_eq!(v["title"], "Title");
    assert_eq!(v["description"], "Text");
    assert_eq!(v["site"], "Site");
    assert!(
        v["image"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(v["pageHost"], "news.example.com");
    assert_eq!(v["imageHost"], "img.example.com");
    // No tracking parameter and no fragment left the program; the picture is a second request.
    assert_eq!(
        fetch.asked(),
        vec![
            (
                "https://news.example.com/story?id=3".to_string(),
                Kind::Page
            ),
            ("https://img.example.com/p.png".to_string(), Kind::Picture),
        ]
    );
    assert!(changes.load(Ordering::SeqCst) >= 2);
    // A second click on the same link does not fetch again.
    assert!(s.request(LINK));
    assert_eq!(fetch.asked().len(), 2);
    // Closing it forgets it; it is idle again and needs a new click.
    s.dismiss(LINK);
    assert_eq!(state(&s, LINK)["state"], "idle");
    assert_eq!(fetch.asked().len(), 2);
}

#[test]
fn the_master_switch_stops_everything_and_is_remembered() {
    let dir = crate::core::settings::temp_dir("linkpreview-switch");
    let file = dir.join("link-previews.json");
    let (fetch, parser) = (ok_fetch(), Parser::new(text_preview(), 100));
    let (s, _rt, _) = service(fetch.clone(), parser.clone(), Some(file.clone()));
    assert!(s.enabled(), "the default is: available on click");
    s.request(LINK);
    settle(&s, LINK);
    s.set_enabled(false);
    assert_eq!(state(&s, LINK)["state"], "off");
    assert!(!s.request("https://other.example.com/"));
    assert_eq!(fetch.asked().len(), 2, "no request while off");
    // The next run reads it.
    let (s2, _rt2, _) = service(fetch.clone(), parser.clone(), Some(file.clone()));
    assert!(!s2.enabled());
    s2.set_enabled(true);
    let (s3, _rt3, _) = service(fetch, parser, Some(file.clone()));
    assert!(s3.enabled());
    // The file holds the switch and nothing else; a broken file means "on".
    assert_eq!(
        std::fs::read_to_string(&file).unwrap().trim(),
        r#"{"enabled":true}"#
    );
    std::fs::write(&file, b"garbage").unwrap();
    assert!(load_enabled(&file));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn addresses_that_cannot_be_previewed_never_reach_the_fetch() {
    let (fetch, parser) = (ok_fetch(), Parser::new(text_preview(), 100));
    let (s, _rt, _) = service(fetch.clone(), parser, None);
    for bad in [
        "http://example.com/",
        "https://127.0.0.1/",
        "https://localhost/",
        "https://192.168.0.1/x",
        "https://example.com:8443/",
        "https://user:pw@example.com/",
        "javascript:alert(1)",
        "data:text/html,<script>1</script>",
        "file:///etc/passwd",
        "",
        "not a url",
    ] {
        assert!(!s.request(bad), "{bad:?}");
        assert_eq!(state(&s, bad)["state"], "none", "{bad:?}");
        assert_eq!(s.host_of(bad), "");
    }
    assert!(fetch.asked().is_empty());
}

#[test]
fn failures_have_a_reason_and_a_second_click_tries_again() {
    for (fail, key) in [
        (Fail::Failed, "fetch"),
        (Fail::TooLarge, "fetch"),
        (Fail::Blocked, "blocked"),
        (Fail::Url, "address"),
        (Fail::Limit, "limit"),
        (Fail::Proxy, "proxy"),
    ] {
        let fetch = Fake::new(move |_, _| Err(fail));
        let (s, _rt, _) = service(fetch.clone(), Parser::new(text_preview(), 1), None);
        s.request(LINK);
        let v = settle(&s, LINK);
        assert_eq!(
            (v["state"].as_str(), v["error"].as_str()),
            (Some("failed"), Some(key))
        );
        s.request(LINK);
        settle(&s, LINK);
        assert_eq!(fetch.asked().len(), 2, "tried again");
    }
    // A page without anything to show.
    let (s, _rt, _) = service(ok_fetch(), Parser::new(LinkPreview::default(), 1), None);
    s.request(LINK);
    assert_eq!(settle(&s, LINK)["error"], "empty");
    // No decoder: there is no fallback parser in this process.
    let fetch = ok_fetch();
    let (s, _rt, _) = service(fetch, Arc::new(NoParser), None);
    s.request(LINK);
    assert_eq!(settle(&s, LINK)["error"], "parser");
}

#[test]
fn a_missing_picture_leaves_the_text() {
    // The picture fetch fails.
    let fetch = Fake::new(|url, kind| match kind {
        Kind::Page => page(url, b"<title>x</title>"),
        Kind::Picture => Err(Fail::Failed),
    });
    let (s, _rt, _) = service(fetch, Parser::new(text_preview(), 100), None);
    s.request(LINK);
    let v = settle(&s, LINK);
    assert_eq!(
        (v["state"].as_str(), v["title"].as_str()),
        (Some("done"), Some("Title"))
    );
    assert!(v["image"].is_null());
    // A picture over the display limit is dropped.
    let (s, _rt, _) = service(
        ok_fetch(),
        Parser::new(text_preview(), MAX_PICTURE_PNG + 1),
        None,
    );
    s.request(LINK);
    let v = settle(&s, LINK);
    assert!(v["image"].is_null() && v["title"] == "Title");
}

#[test]
fn what_a_decoder_says_is_cleaned_again() {
    let hostile = LinkPreview {
        title: Some(format!("a\u{202e}b\u{0}c\n\td{}", "x".repeat(5000))),
        description: Some("<img src=x onerror=alert(1)>\u{200b}\u{2066}".into()),
        site_name: Some("\u{202a}\u{202c}".into()),
        image_url: None,
    };
    let (s, _rt, _) = service(ok_fetch(), Parser::new(hostile, 1), None);
    s.request(LINK);
    let v = settle(&s, LINK);
    let title = v["title"].as_str().unwrap();
    assert!(title.starts_with("abc d") && title.chars().count() <= MAX_TITLE);
    assert!(!title.chars().any(char::is_control));
    // Markup is only text (QML shows these strings as plain text).
    assert_eq!(v["description"], "<img src=x onerror=alert(1)>");
    assert!(v["site"].is_null());
    // `plain` itself.
    assert_eq!(plain("  ", 5), None);
    assert_eq!(plain("a\u{a0}\u{a0}b", 5).as_deref(), Some("a b"));
}

#[test]
fn a_space_at_the_cut_does_not_go_over_the_limit() {
    // The space was added before the character and the limit checked after it, so a decoder
    // answer cut after a space gave one character more than the limit.
    let over = format!("{} b", "a".repeat(MAX_TITLE - 1));
    assert_eq!(plain(&over, MAX_TITLE).unwrap(), "a".repeat(MAX_TITLE - 1));
    let fits = format!("{} bc", "a".repeat(MAX_TITLE - 2));
    assert_eq!(
        plain(&fits, MAX_TITLE).unwrap(),
        format!("{} b", "a".repeat(MAX_TITLE - 2))
    );
}

#[test]
fn a_decoder_cannot_make_the_fetch_leave_the_rules() {
    // The picture address the decoder names is fetched through the same open mode, which
    // refuses everything that is not a public https name.
    let fetch = NetFetch::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for bad in [
        "javascript:alert(1)",
        "data:image/png;base64,AAAA",
        "http://img.example.com/p.png",
        "https://127.0.0.1/p.png",
        "https://localhost/p.png",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            rt.block_on(fetch.get(bad, Kind::Picture)).err(),
            Some(Fail::Url),
            "{bad}"
        );
    }
}

#[test]
fn the_connection_log_gets_one_line_per_request_with_the_host_only() {
    let mock = Arc::new(MockFetch::new());
    let preview = LinkPreview {
        image_url: Some("https://cdn.example.invalid/p.png".into()),
        ..text_preview()
    };
    let (s, _rt, _) = service(mock, Parser::new(preview, 50), None);
    let log: Arc<Mutex<Vec<TrafficRecord>>> = Arc::default();
    let l = log.clone();
    s.on_traffic(Arc::new(move |r| lock(&l).push(r)));
    let link = "https://news.example.invalid/story?secret=1&utm_medium=x";
    s.request(link);
    settle(&s, link);
    let log = lock(&log).clone();
    // The page, then the picture the parser named (the mock answers both).
    assert_eq!(log.len(), 2);
    for r in &log {
        assert_eq!(r.feature, FEATURE);
        assert!(!r.host.contains('/') && !r.host.contains('?'));
        assert_eq!(r.category, DataCategory::Messages);
    }
    assert_eq!(log[0].host, "news.example.invalid");
    assert_eq!(log[1].host, "cdn.example.invalid");
}

#[test]
fn a_wipe_drops_what_was_under_way() {
    struct Slow;
    impl PageFetch for Slow {
        fn get<'a>(&'a self, url: &'a str, _k: Kind) -> BoxFuture<'a, Result<Fetched, Fail>> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                page(url, b"<title>x</title>")
            })
        }
    }
    let (s, _rt, _) = service(Arc::new(Slow), Parser::new(text_preview(), 1), None);
    s.request(LINK);
    s.forget_all();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        state(&s, LINK)["state"],
        "idle",
        "the old result did not come back"
    );
}

#[test]
fn the_oldest_finished_preview_goes_when_there_are_too_many() {
    let (s, _rt, _) = service(ok_fetch(), Parser::new(text_preview(), 1), None);
    for i in 0..(MAX_ENTRIES + 5) {
        let u = format!("https://e{i}.example.com/");
        s.request(&u);
        settle(&s, &u);
    }
    assert!(lock(&s.shared.entries).map.len() <= MAX_ENTRIES);
    assert_eq!(state(&s, "https://e0.example.com/")["state"], "idle");
    assert_eq!(
        state(&s, &format!("https://e{}.example.com/", MAX_ENTRIES + 4))["state"],
        "done"
    );
}
