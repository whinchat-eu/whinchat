//! The tracker remover for links: takes tracking parameters (`utm_*`, `fbclid`, ...) out of an
//! `http(s)` address and unwraps a few well-known redirect wrappers, locally and without a
//! network request. Pure functions of text.
//!
//! What it promises (tests and the fuzz target `tracker_links` check it):
//!
//! - The scheme, user information, host, port, path and fragment stay byte for byte as they were;
//!   only whole query parameters named in the list go, and the others keep their order and
//!   their spelling.
//! - A wrapper (`safelinks.protection.outlook.com`, `l.facebook.com`, `google.com/url`, ...) is
//!   replaced by the address it carries, when that is a plain `http(s)` address (see
//!   [`markdown::safe_url`]). Nothing is ever fetched to find it out.
//! - `clean(clean(x)) == clean(x)`: every step makes the text shorter, and it goes on until none
//!   applies.
//! - An address that is not `http(s)`, or longer than [`MAX_INPUT_BYTES`], is left alone.

use std::collections::BTreeSet;

use super::markdown::safe_url;

/// The default list, one name per line (`data/tracking-params.txt`).
pub const DEFAULTS_TEXT: &str = include_str!("../../data/tracking-params.txt");
/// How many names a list holds.
pub const MAX_PATTERNS: usize = 200;
/// The longest name (characters).
pub const MAX_PATTERN_CHARS: usize = 64;
/// A wildcard needs at least this many characters before the `*`.
const MIN_PREFIX: usize = 3;
/// Longer addresses are not touched (the work stays bounded).
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// A name of the list in its stored form: lower case, `[a-z0-9_.-]`, at most one `*` and only at
/// the end (a prefix of at least three characters). `None` for anything else.
pub fn normalize_pattern(text: &str) -> Option<String> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() || t.chars().count() > MAX_PATTERN_CHARS {
        return None;
    }
    let (stem, star) = t
        .strip_suffix('*')
        .map_or((t.as_str(), false), |s| (s, true));
    let ok = stem
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'));
    (ok && (!star || stem.chars().count() >= MIN_PREFIX) && !stem.is_empty()).then_some(t)
}

/// A list cleaned up: invalid names dropped, duplicates removed (the first stays), at most
/// [`MAX_PATTERNS`] names.
pub fn normalize_list<I: IntoIterator<Item = String>>(list: I) -> Vec<String> {
    let mut seen = BTreeSet::new();
    list.into_iter()
        .filter_map(|p| normalize_pattern(&p))
        .filter(|p| seen.insert(p.clone()))
        .take(MAX_PATTERNS)
        .collect()
}

/// The names of a list text (one per line, `#` starts a comment line).
pub fn parse_list(text: &str) -> Vec<String> {
    normalize_list(
        text.lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .map(String::from),
    )
}

/// The built-in list.
pub fn default_patterns() -> Vec<String> {
    parse_list(DEFAULTS_TEXT)
}

/// The names to remove, ready to match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    exact: BTreeSet<String>,
    prefixes: Vec<String>,
}

impl Rules {
    /// From stored names (invalid ones are ignored).
    pub fn new(patterns: &[String]) -> Self {
        let mut r = Self::default();
        for p in normalize_list(patterns.iter().cloned()) {
            match p.strip_suffix('*') {
                Some(prefix) => r.prefixes.push(prefix.to_string()),
                None => {
                    r.exact.insert(p);
                }
            }
        }
        r
    }

    pub fn defaults() -> Self {
        Self::new(&default_patterns())
    }

    /// Whether a parameter name (already lower case) is on the list.
    pub fn matches(&self, name: &str) -> bool {
        self.exact.contains(name) || self.prefixes.iter().any(|p| name.starts_with(p.as_str()))
    }
}

/// What [`clean`] made of an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleaned {
    pub url: String,
    /// How many parameters were taken out.
    pub removed: usize,
    /// A redirect wrapper was replaced by the address it carried.
    pub unwrapped: bool,
}

impl Cleaned {
    pub fn changed(&self) -> bool {
        self.removed > 0 || self.unwrapped
    }
}

/// An address cut into the pieces the remover looks at.
struct Parts<'a> {
    /// Everything before the `?` (or the `#`).
    base: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
    /// Lower case, without user information, port and a trailing dot.
    host: String,
    /// From the first `/` after the host to the end of `base`; `/` when there is none.
    path: &'a str,
}

impl<'a> Parts<'a> {
    fn of(url: &'a str) -> Option<Self> {
        let lead = |n: usize, s: &str| url.get(..n).is_some_and(|p| p.eq_ignore_ascii_case(s));
        let rest_at = if lead(8, "https://") {
            8
        } else if lead(7, "http://") {
            7
        } else {
            return None;
        };
        let (front, fragment) = match url.split_once('#') {
            Some((f, g)) => (f, Some(g)),
            None => (url, None),
        };
        let (base, query) = match front.split_once('?') {
            Some((b, q)) => (b, Some(q)),
            None => (front, None),
        };
        let after_scheme = base.get(rest_at..)?;
        let auth_end = after_scheme.find('/').unwrap_or(after_scheme.len());
        let (authority, path) = after_scheme.split_at(auth_end);
        let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = match hostport.rsplit_once(':') {
            Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => hostport,
        };
        Some(Self {
            base,
            query,
            fragment,
            host: host.trim_end_matches('.').to_ascii_lowercase(),
            path: if path.is_empty() { "/" } else { path },
        })
    }
}

/// The value of `%XX` escapes; `None` when one is not valid or the result is not UTF-8.
fn decode_strict(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            // `from_str_radix` also takes a sign: only hex digits are an escape.
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A parameter name as the list sees it: escapes decoded as far as they are valid, lower case.
fn name_of(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(v) = hex {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_lowercase()
}

/// The redirect wrappers, by host and path: which parameters may carry the target.
fn wrapper_params(host: &str, path: &str) -> &'static [&'static str] {
    match (host, path) {
        (h, _) if h.ends_with(".safelinks.protection.outlook.com") => &["url"],
        ("l.facebook.com" | "lm.facebook.com", "/l.php") => &["u"],
        ("www.google.com" | "google.com", "/url") => &["q", "url"],
        ("l.instagram.com", "/") => &["u"],
        ("www.youtube.com" | "youtube.com", "/redirect") => &["q"],
        _ => &[],
    }
}

/// The address a wrapper carries; `None` when it is none, or the carried text is not a plain
/// `http(s)` address.
fn unwrap_target(p: &Parts<'_>) -> Option<String> {
    let names = wrapper_params(&p.host, p.path);
    if names.is_empty() {
        return None;
    }
    // The first parameter of a known name that has a value decides (Google sends an empty `q=`
    // before the `url=`); a second one with a value is never tried.
    let value = p.query?.split('&').find_map(|piece| {
        let (k, v) = piece.split_once('=')?;
        (!v.is_empty() && names.contains(&name_of(k).as_str())).then_some(v)
    })?;
    let target = decode_strict(value)?;
    // Not the wrapper again as a way to grow, and nothing the interface would not link.
    safe_url(&target).filter(|t| t.len() < p.base.len() + p.query.map_or(0, str::len))
}

/// The address without the parameters of the list; how many went.
fn strip(p: &Parts<'_>, rules: &Rules) -> Option<(String, usize)> {
    let query = p.query?;
    let mut kept = Vec::new();
    let mut removed = 0;
    for piece in query.split('&') {
        let name = piece.split_once('=').map_or(piece, |(k, _)| k);
        if !name.is_empty() && rules.matches(&name_of(name)) {
            removed += 1;
        } else {
            kept.push(piece);
        }
    }
    if removed == 0 {
        return None;
    }
    let mut out = String::from(p.base);
    let q = kept.join("&");
    if !q.is_empty() {
        out.push('?');
        out.push_str(&q);
    }
    if let Some(f) = p.fragment {
        out.push('#');
        out.push_str(f);
    }
    Some((out, removed))
}

/// Cleans an address. See the module text for what stays and what goes.
pub fn clean(url: &str, rules: &Rules) -> Cleaned {
    let mut out = Cleaned {
        url: url.to_string(),
        removed: 0,
        unwrapped: false,
    };
    if url.len() > MAX_INPUT_BYTES {
        return out;
    }
    // Every round makes the text strictly shorter, so this ends.
    while let Some(p) = Parts::of(&out.url) {
        if let Some(inner) = unwrap_target(&p) {
            out.url = inner;
            out.unwrapped = true;
        } else if let Some((next, n)) = strip(&p, rules) {
            out.url = next;
            out.removed += n;
        } else {
            break;
        }
    }
    out
}

fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The rich text of a message (`markdown::render`) with every link cleaned. A link whose text is
/// its own address shows the cleaned address too. Text that is no output of the renderer comes
/// back unchanged where it does not fit.
pub fn rewrite_html(html: &str, rules: &Rules) -> String {
    const OPEN: &str = "<a href=\"";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(OPEN) {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let tail = &tail[OPEN.len()..];
        let Some(end) = tail.find("\">") else {
            out.push_str(OPEN);
            rest = tail;
            continue;
        };
        let (href, after) = (&tail[..end], &tail[end + 2..]);
        let plain = href.replace("&amp;", "&");
        let cleaned = clean(&plain, rules);
        if !cleaned.changed() {
            out.push_str(OPEN);
            out.push_str(href);
            out.push_str("\">");
            rest = after;
            continue;
        }
        let new_href = escape_attr(&cleaned.url);
        out.push_str(OPEN);
        out.push_str(&new_href);
        out.push_str("\">");
        // The label is the address itself: show the cleaned one.
        match after.find("</a>") {
            Some(close) if after[..close] == *href => {
                out.push_str(&new_href);
                rest = &after[close..];
            }
            _ => rest = after,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules::defaults()
    }

    fn c(url: &str) -> String {
        clean(url, &rules()).url
    }

    #[test]
    fn the_default_list_reads_and_has_the_known_names() {
        let list = default_patterns();
        for name in [
            "utm_*", "fbclid", "gclid", "msclkid", "mc_eid", "_hsenc", "ref_",
        ] {
            assert!(list.contains(&name.to_string()), "{name}");
        }
        assert!(list.len() < MAX_PATTERNS);
        // Parameters that can select content are never on it.
        for name in ["ref", "source", "id", "q", "v", "page", "url", "u"] {
            assert!(!list.contains(&name.to_string()), "{name}");
            assert!(!rules().matches(name), "{name}");
        }
    }

    #[test]
    fn tracking_parameters_go_and_the_rest_stays_in_order() {
        assert_eq!(
            c("https://example.invalid/a/b?x=1&utm_source=n&y=2&fbclid=abc&z#frag"),
            "https://example.invalid/a/b?x=1&y=2&z#frag"
        );
        assert_eq!(
            c("https://example.invalid/?utm_source=a&utm_medium=b"),
            "https://example.invalid/"
        );
        assert_eq!(
            c("https://example.invalid?gclid=1"),
            "https://example.invalid"
        );
        assert_eq!(
            c("https://example.invalid/p?UTM_Campaign=x&Keep=Me"),
            "https://example.invalid/p?Keep=Me"
        );
        assert_eq!(
            c("https://example.invalid/p?%75tm_source=x&k=1"),
            "https://example.invalid/p?k=1"
        );
        // A fragment is never read as parameters.
        assert_eq!(
            c("https://example.invalid/p#utm_source=x"),
            "https://example.invalid/p#utm_source=x"
        );
        // Nothing to do: the very same text.
        for same in [
            "https://example.invalid/p?a=1&&b=%zz&c",
            "http://user:pw@example.invalid:8080/p?a=1",
            "https://example.invalid/?",
            "https://xn--bcher-kva.example/?q=B%C3%BCcher",
            "https://example.invalid/?ref=main&source=x",
        ] {
            assert_eq!(c(same), same);
        }
    }

    #[test]
    fn user_information_host_and_port_are_never_touched() {
        assert_eq!(
            c("https://user:pw@Example.INVALID:8443/p?utm_source=x&a=1"),
            "https://user:pw@Example.INVALID:8443/p?a=1"
        );
    }

    #[test]
    fn only_http_and_https_are_handled() {
        for other in [
            "ftp://example.invalid/?utm_source=x",
            "javascript:alert(1)//?utm_source=x",
            "mailto:a@example.invalid?utm_source=x",
            "",
            "https://",
            "not a link ?utm_source=x",
        ] {
            assert_eq!(c(other), other);
        }
        assert_eq!(
            c("HTTPS://example.invalid/?utm_source=x"),
            "HTTPS://example.invalid/"
        );
    }

    #[test]
    fn known_wrappers_are_unwrapped_locally() {
        let enc = "https%3A%2F%2Fexample.invalid%2Fpage%3Fid%3D7%26utm_source%3Dx";
        for wrapper in [
            format!(
                "https://eur01.safelinks.protection.outlook.com/?url={enc}&data=05%7C01&sdata=abc&reserved=0"
            ),
            format!("https://l.facebook.com/l.php?u={enc}&h=AT0abc"),
            format!("https://www.google.com/url?sa=t&q={enc}&usg=abc"),
            // Google's own links carry an empty `q=` before the `url=`.
            format!("https://www.google.com/url?sa=t&rct=j&q=&esrc=s&url={enc}&usg=abc"),
            format!("https://l.instagram.com/?u={enc}&e=abc"),
            format!("https://www.youtube.com/redirect?event=video&q={enc}&redir_token=abc"),
        ] {
            let r = clean(&wrapper, &rules());
            assert_eq!(r.url, "https://example.invalid/page?id=7", "{wrapper}");
            assert!(r.unwrapped && r.removed == 1);
        }
    }

    #[test]
    fn a_sign_is_no_hex_digit_in_an_escape() {
        let sign = "https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.invalid%2F%+f";
        let r = clean(sign, &rules());
        assert!(!r.unwrapped, "{}", r.url);
        assert_eq!(r.url, sign);
        assert_eq!(
            clean("https://example.invalid/?utm%+5fsource=1", &rules()).removed,
            0
        );
    }

    #[test]
    fn a_wrapper_with_a_bad_target_stays_as_it_is() {
        let host = "https://l.facebook.com/l.php?u=";
        for bad in [
            "javascript%3Aalert(1)",
            "ftp%3A%2F%2Fexample.invalid%2F",
            "https%3A%2F%2Fuser%40example.invalid%2F",
            "https%3A%2F%2Fexample.invalid%2F%0Aevil",
            "https%3A%2F%2Fexample.invalid%2F%zz",
            "%FF%FE",
            "https%3A%2F%2F",
            "",
        ] {
            let url = format!("{host}{bad}");
            assert_eq!(c(&url), url, "{bad}");
        }
        // Other paths and hosts are no wrappers.
        let other = "https://l.facebook.com/other?u=https%3A%2F%2Fexample.invalid%2F";
        assert_eq!(c(other), other);
        let lookalike = "https://evil-safelinks.protection.outlook.com.example.invalid/?url=https%3A%2F%2Fa.invalid%2F";
        assert_eq!(c(lookalike), lookalike);
        let google = "https://www.google.com/search?q=https%3A%2F%2Fexample.invalid%2F";
        assert_eq!(c(google), google);
    }

    #[test]
    fn nested_wrappers_unwrap_all_the_way_and_the_result_is_stable() {
        let inner = "https://example.invalid/x?utm_source=1&k=v";
        let enc = |s: &str| s.bytes().map(|b| format!("%{b:02X}")).collect::<String>();
        let once = format!("https://l.facebook.com/l.php?u={}", enc(inner));
        let twice = format!("https://www.google.com/url?q={}", enc(&once));
        assert_eq!(c(&twice), "https://example.invalid/x?k=v");
        assert_eq!(c(&c(&twice)), c(&twice));
    }

    #[test]
    fn the_list_is_checked_when_it_is_read() {
        let got = normalize_list(
            [
                "UTM_*",
                "fbclid",
                "fbclid",
                "x*",
                "ab*",
                "a b",
                "",
                "*",
                "q?",
                "ok.name-1",
                "ü",
                &"a".repeat(65),
            ]
            .map(String::from),
        );
        assert_eq!(got, ["utm_*", "fbclid", "ok.name-1"]);
        let many: Vec<String> = (0..500).map(|i| format!("p{i}x")).collect();
        assert_eq!(normalize_list(many).len(), MAX_PATTERNS);
        assert_eq!(
            parse_list("# c\nutm_*\n\n  gclid  \n#fbclid"),
            ["utm_*", "gclid"]
        );
    }

    #[test]
    fn a_user_list_replaces_the_default() {
        let r = Rules::new(&["mine".to_string(), "t_*".to_string(), "xyz*".to_string()]);
        assert_eq!(
            clean(
                "https://example.invalid/?mine=1&utm_source=2&xyz=3&t_a=4&k=5",
                &r
            )
            .url,
            "https://example.invalid/?utm_source=2&t_a=4&k=5"
        );
        // An empty list removes nothing.
        let none = Rules::new(&[]);
        let u = "https://example.invalid/?utm_source=2";
        assert_eq!(clean(u, &none).url, u);
    }

    #[test]
    fn rich_text_links_are_cleaned_with_their_label() {
        let r = rules();
        let html = "see <a href=\"https://example.invalid/a?x=1&amp;utm_source=n&amp;y=2\">https://example.invalid/a?x=1&amp;utm_source=n&amp;y=2</a> and <a href=\"https://example.invalid/b?utm_source=n\">the page</a> and <a href=\"https://example.invalid/c?k=1\">c</a>";
        assert_eq!(
            rewrite_html(html, &r),
            "see <a href=\"https://example.invalid/a?x=1&amp;y=2\">https://example.invalid/a?x=1&amp;y=2</a> and <a href=\"https://example.invalid/b\">the page</a> and <a href=\"https://example.invalid/c?k=1\">c</a>"
        );
        for odd in [
            "",
            "<a href=\"",
            "<a href=\"x",
            "<a href=\"x\">",
            "plain text",
            "<a href=\"\">\"></a>",
        ] {
            let _ = rewrite_html(odd, &r);
        }
        let unchanged = "<b>x</b> <a href=\"https://example.invalid/\">y</a>";
        assert_eq!(rewrite_html(unchanged, &r), unchanged);
    }

    // ---- properties, over many generated addresses (no extra crate: a small generator) ----

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[usize::try_from(self.next() % items.len() as u64).unwrap()]
        }
    }

    const NAMES: &[&str] = &[
        "a",
        "k",
        "id",
        "q",
        "utm_source",
        "UTM_Medium",
        "fbclid",
        "gclid",
        "ref",
        "ref_",
        "%75tm_x",
        "%zz",
        "",
        "x%",
        "pd_rd_i",
        "mc_eid",
        "ü",
        "v",
        "msclkid",
        "%ff",
    ];
    const VALUES: &[&str] = &[
        "",
        "1",
        "two",
        "a%20b",
        "%zz",
        "ü",
        "https%3A%2F%2Fexample.invalid%2F",
        "=",
        "%",
    ];
    const HOSTS: &[&str] = &[
        "example.invalid",
        "EXAMPLE.invalid:8080",
        "user:pw@example.invalid",
        "xn--bcher-kva.example",
        "[::1]:80",
        "l.facebook.com",
        "www.google.com",
        "eu.safelinks.protection.outlook.com",
        "bücher.example",
    ];
    const PATHS: &[&str] = &[
        "", "/", "/a/b", "/l.php", "/url", "/a%2Fb/", "/ü", "//", "/p;x=1",
    ];
    const FRAGS: &[&str] = &["", "#", "#top", "#utm_source=x&a", "#a?b#c"];

    fn generated(rng: &mut Rng) -> String {
        let scheme = rng.pick(&["http://", "https://", "HTTPS://", "ftp://", ""]);
        let mut s = format!("{scheme}{}{}", rng.pick(HOSTS), rng.pick(PATHS));
        if !rng.next().is_multiple_of(4) {
            s.push('?');
            let n = rng.next() % 6;
            for i in 0..n {
                if i > 0 {
                    s.push('&');
                }
                let name = rng.pick(NAMES);
                s.push_str(name);
                if !rng.next().is_multiple_of(3) {
                    s.push('=');
                    s.push_str(rng.pick(VALUES));
                }
            }
        }
        s.push_str(rng.pick(FRAGS));
        s
    }

    fn pieces(url: &str) -> (String, Vec<String>, String) {
        let (front, frag) = url.split_once('#').map_or((url, ""), |(f, g)| (f, g));
        let (base, q) = front.split_once('?').map_or((front, ""), |(b, q)| (b, q));
        (
            base.to_string(),
            q.split('&')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect(),
            frag.to_string(),
        )
    }

    #[test]
    fn properties_hold_for_generated_addresses() {
        let r = rules();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..30_000 {
            let url = generated(&mut rng);
            let once = clean(&url, &r);
            let lower = url.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                assert_eq!(once.url, url);
                continue;
            }
            // Idempotent.
            assert_eq!(clean(&once.url, &r).url, once.url, "{url}");
            assert!(once.url.len() <= url.len(), "{url}");
            if once.unwrapped {
                continue;
            }
            // Nothing but whole parameters of the list went; host, path and fragment are the same.
            let ((b0, q0, f0), (b1, q1, f1)) = (pieces(&url), pieces(&once.url));
            assert_eq!((&b0, &f0), (&b1, &f1), "{url}");
            let mut it = q0.iter();
            for k in &q1 {
                // The kept ones are a subsequence of the old ones: same spelling, same order.
                assert!(it.any(|o| o == k), "{url} -> {}", once.url);
            }
            for gone in q0.iter().filter(|p| !q1.contains(p)) {
                let name = gone.split_once('=').map_or(gone.as_str(), |(k, _)| k);
                assert!(r.matches(&name_of(name)), "{gone} of {url}");
            }
            // A parameter of the list is not left behind.
            for left in &q1 {
                let name = left.split_once('=').map_or(left.as_str(), |(k, _)| k);
                assert!(!r.matches(&name_of(name)), "{left} of {url}");
            }
        }
    }

    #[test]
    fn hostile_input_does_not_panic_or_grow() {
        let r = rules();
        let long = format!(
            "https://example.invalid/?{}",
            "utm_source=1&".repeat(100_000)
        );
        assert_eq!(clean(&long, &r).url, long, "over the bound: untouched");
        let wide = format!("https://example.invalid/?{}k=1", "utm_a=1&".repeat(1500));
        assert_eq!(clean(&wide, &r).url, "https://example.invalid/?k=1");
        // Wrappers that carry themselves, many levels deep.
        let mut url = "https://example.invalid/end".to_string();
        for _ in 0..8 {
            let enc: String = url.bytes().map(|b| format!("%{b:02X}")).collect();
            url = format!("https://l.facebook.com/l.php?u={enc}");
            if url.len() > 6000 {
                break;
            }
        }
        let got = clean(&url, &r);
        assert!(got.url.starts_with("https://") && got.url.len() <= url.len());
        assert_eq!(clean(&got.url, &r).url, got.url);
        for s in [
            "https://\u{0}/?utm_source=x",
            "https://example.invalid/?utm_source=\u{202e}x&a=\u{1F600}",
            "https://example.invalid/?%E0%A4%A=1",
            "https://@/?a",
            "https://:::/?a",
            "http://[/?gclid=1",
            "https://example.invalid/#?utm_source=1",
            "https://a/?&&&&",
            "https://a/?=&=",
            "ＨＴＴＰ://example.invalid/?utm_source=1",
        ] {
            let once = clean(s, &r);
            assert_eq!(clean(&once.url, &r).url, once.url, "{s:?}");
        }
        // Multi-byte characters around the scheme length never cut a character.
        for s in ["https:/é/x", "httpsé://x", "http:é//x", "héttp://x"] {
            assert_eq!(c(s), s);
        }
    }
}
