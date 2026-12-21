//! Everything that goes into a report passes through here. The functions are total: any input
//! gives a short, plain, harmless string.
//!
//! The log tail is the application's own log after its writer scrubbed it (credentials), taken
//! through the personal-data level of `whinchat-redact` (names, e-mail addresses, message
//! text), and then through the rules below: addresses with queries lose them, host names,
//! IP addresses and long opaque runs go, quoted strings and the values of `key=value` fields
//! are masked, and only warnings and errors are kept.

use std::sync::OnceLock;

use regex::Regex;
use whinchat_redact::{Level, redact};

/// A line of plain text: no control characters, spaces collapsed, at most `max` characters.
pub fn short(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut space = false;
    for c in s.chars() {
        if c.is_control() || c.is_whitespace() || is_invisible(c) {
            space = !out.is_empty();
            continue;
        }
        // A pending blank and the character must both fit.
        if count + usize::from(space) + 1 > max {
            break;
        }
        if space {
            out.push(' ');
            count += 1;
            space = false;
        }
        out.push(c);
        count += 1;
    }
    out
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{061c}'
    )
}

/// `gui`, `decoder`, `plugin-host`, `host:<backend>`: lower case letters, digits, `-` and `:`,
/// at most 32 characters; anything else is `unknown`.
pub fn component(s: &str) -> String {
    let ok = !s.is_empty()
        && s.len() <= 32
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == ':');
    if ok {
        s.to_string()
    } else {
        "unknown".to_string()
    }
}

/// The place of a panic as `crates/<crate>/src/<file>.rs:<line>`: the part of the path from
/// `crates/` or `src/` on (the folders above are the builder's home folder and have no business
/// in a report), at most one line number, only path characters.
pub fn location(raw: &str) -> String {
    let raw = raw.trim().replace('\\', "/");
    let (path, line) = split_line(&raw);
    let start = path
        .find("crates/")
        .or_else(|| path.rfind("/src/").map(|i| i + 1))
        .or_else(|| path.rfind('/').map(|i| i + 1))
        .unwrap_or(0);
    let tail = &path[start..];
    let clean: String = tail
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        .take(120)
        .collect();
    let clean = clean.trim_matches('/').replace("..", "");
    if clean.is_empty() {
        return String::new();
    }
    match line {
        Some(n) => format!("{clean}:{n}"),
        None => clean,
    }
}

/// `file:12:5` or `file:12` into the file and the first number.
fn split_line(s: &str) -> (&str, Option<u32>) {
    let mut parts = s.rsplitn(3, ':');
    let last = parts.next().unwrap_or("");
    let mid = parts.next();
    let first = parts.next();
    match (first, mid, last.parse::<u32>()) {
        // file:line:column
        (Some(file), Some(line), Ok(_)) => (file, line.parse().ok()),
        // file:line
        (None, Some(file), Ok(line)) => (file, Some(line)),
        _ => (s, None),
    }
}

/// What a process's exit status says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub signal: String,
    pub exit_code: Option<i32>,
}

/// Reads the text of an exit status: `signal: 31 (SIGSYS)`, `exit status: 3`, `exit code: 3`.
/// Only digits and a signal name come out.
pub fn parse_status(text: &str) -> Status {
    let t = text.to_ascii_lowercase();
    let mut st = Status::default();
    if let Some(i) = t.find("signal:") {
        let rest = &text[i + "signal:".len()..];
        let number: String = rest
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .take(3)
            .collect();
        let name: String = rest.find('(').map_or_default(|p| {
            rest[p + 1..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                .take(12)
                .collect()
        });
        st.signal = match (name.is_empty(), number.is_empty()) {
            (false, false) => format!("{name} ({number})"),
            (false, true) => name,
            (true, false) => format!("signal {number}"),
            (true, true) => String::new(),
        };
    }
    for key in ["exit status:", "exit code:"] {
        if let Some(i) = t.find(key) {
            let digits: String = text[i + key.len()..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .take(6)
                .collect();
            if let Ok(n) = digits.parse() {
                st.exit_code = Some(n);
            }
        }
    }
    st
}

/// The function names of a backtrace's `Display` text, without the file lines, the hash suffix of
/// the names or anything else; at most `max` frames, 160 characters each.
pub fn stack(text: &str, max: usize) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            // A frame line is `<number>: <symbol>`; `at <file>:<line>` lines are dropped.
            let (n, sym) = l.split_once(':')?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let sym = sym.trim();
            let sym = match sym.rfind("::h") {
                Some(i)
                    if sym.len() - i == 19
                        && sym[i + 3..].bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    &sym[..i]
                }
                _ => sym,
            };
            let clean: String = sym
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || " :<>&_$,.()[]{}*+-#'".contains(*c))
                .take(160)
                .collect();
            (!clean.is_empty() && !clean.contains("..")).then_some(clean)
        })
        .take(max)
        .collect()
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

fn url_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r#"(?i)\b[a-z][a-z0-9+.-]{1,15}://[^\s"'<>)\]]+"#)
}

fn at_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\S*@\S*")
}

fn quoted_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // A double quote that never closes (or is escaped inside) takes the rest of the line with it.
    re(&R, r#""(?:\\.|[^"\\])*(?:"|$)|'[^']{2,2000}'"#)
}

/// An absolute path with at least two parts: it names the account of the computer or a file.
fn path_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r#"(^|[\s(\[=:,])((?:/[^\s/"'<>]+){2,})"#)
}

fn field_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\b([A-Za-z_][A-Za-z0-9_.]{0,30})=(\S+)")
}

fn opaque_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"[A-Za-z0-9+/_=-]{28,}")
}

fn ipv4_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b")
}

fn ipv6_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // Eight groups, or groups around `::`; a lone `::1` after a blank. A time (`00:00:00`) is none.
    re(
        &R,
        r"(?i)\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|\b(?:[0-9a-f]{1,4}:){1,7}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6})?\b|(?:^|\s)::[0-9a-f:.]*[0-9a-f]\b",
    )
}

/// File name endings that make `name.ext` a file, not a host.
const FILE_ENDINGS: &[&str] = &[
    "rs", "toml", "json", "so", "js", "qml", "c", "h", "cpp", "md", "txt", "log", "ftl", "lock",
    "yml", "yaml", "png", "svg", "wasm", "sh",
];

fn host_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}\b",
    )
}

/// `text` without host names (a name that ends like a file is kept).
fn mask_hosts(text: &str) -> String {
    host_re()
        .replace_all(text, |c: &regex::Captures| {
            let m = &c[0];
            let ending = m.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if FILE_ENDINGS.contains(&ending.as_str()) {
                m.to_string()
            } else {
                "<host>".to_string()
            }
        })
        .into_owned()
}

/// An address without its query, fragment and user information; the host goes unless it is kept.
fn mask_url(url: &str, keep_hosts: bool) -> String {
    let scheme_end = url.find("://").unwrap_or(0);
    let scheme = &url[..scheme_end];
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..authority_end].rsplit('@').next().unwrap_or("");
    let host = if keep_hosts {
        authority.to_string()
    } else {
        "<host>".to_string()
    };
    // The path may name things (a user, a room): only the first folder is kept.
    let path = &rest[authority_end..];
    let path = path.split(['?', '#']).next().unwrap_or("");
    let first = path.split('/').nth(1).unwrap_or("");
    let path = if first.is_empty() || first.len() > 24 {
        String::new()
    } else {
        format!("/{first}/...")
    };
    format!("{scheme}://{host}{path}")
}

/// One log line, cleaned for a report; `None` when nothing is left of it, or when it is not a
/// warning or an error.
pub fn log_line(line: &str, keep_hosts: bool) -> Option<String> {
    // Cleaned first and cut only at the end, so a secret is never cut in the middle.
    let line = short(line, 8000);
    // Only levels WARN and ERROR (the application's writer logs `warn` by default; a developer
    // may have asked for more, and that more stays out of reports).
    let head: String = line.chars().take(48).collect();
    if !(head.contains(" WARN ")
        || head.contains(" ERROR ")
        || head.starts_with("WARN ")
        || head.starts_with("ERROR "))
    {
        return None;
    }
    // Names, e-mail addresses, message text and subjects (and the credentials again).
    let mut out = redact(&line, Level::Personal);
    out = url_re()
        .replace_all(&out, |c: &regex::Captures| mask_url(&c[0], keep_hosts))
        .into_owned();
    // Whatever still has an `@` in it (an address the redactor's pattern did not recognise, for
    // example one with a non-ASCII domain) goes with its whole word.
    out = at_re().replace_all(&out, "<email>").into_owned();
    out = quoted_re().replace_all(&out, "\"<text>\"").into_owned();
    out = path_re().replace_all(&out, "${1}<path>").into_owned();
    out = field_re()
        .replace_all(&out, |c: &regex::Captures| {
            let v = &c[2];
            // Numbers, and a few words that name a state, are not data about people.
            if v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()) {
                c[0].to_string()
            } else {
                format!("{}=<v>", &c[1])
            }
        })
        .into_owned();
    out = ipv4_re().replace_all(&out, "<ip>").into_owned();
    out = ipv6_re().replace_all(&out, "<ip>").into_owned();
    if !keep_hosts {
        out = mask_hosts(&out);
    }
    out = opaque_re().replace_all(&out, "<redacted>").into_owned();
    let out = short(&out, crate::model::MAX_LINE_CHARS);
    (!out.is_empty()).then_some(out)
}

/// The last `max` usable lines of `lines`, cleaned, oldest first.
pub fn log_tail(lines: &[String], max: usize, keep_hosts: bool) -> Vec<String> {
    let mut out: Vec<String> = lines
        .iter()
        .rev()
        .filter_map(|l| log_line(l, keep_hosts))
        .take(max)
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_text_never_exceeds_its_cap_even_with_a_blank_at_the_edge() {
        assert_eq!(short("ab cd", 3), "ab");
        assert_eq!(short("ab cd", 4), "ab c");
        assert_eq!(short("a b c d", 5), "a b c");
        assert_eq!(short("abc", 0), "");
        for max in 0..8 {
            assert!(short("x y z x y z", max).chars().count() <= max);
        }
    }

    #[test]
    fn paths_and_unclosed_quotes_do_not_leave_the_machine() {
        let out = log_line(
            "WARN a: cannot open /home/alice/.local/share/x/db failed",
            false,
        )
        .unwrap();
        assert!(!out.contains("alice") && out.contains("<path>"), "{out}");
        let out = log_line("ERROR a: body was \"secret words and more", false).unwrap();
        assert!(!out.contains("secret"), "{out}");
        let out = log_line(r#"ERROR a: body was "he said \"hidden\" then" end"#, false).unwrap();
        assert!(!out.contains("hidden") && !out.contains("said"), "{out}");
    }

    #[test]
    fn an_address_with_an_unusual_domain_is_removed_whole() {
        for raw in [
            "WARN a: could not mail user.name@b\u{fc}cher.example now",
            "WARN a: could not mail useh@e\u{fffd}.example now",
            "ERROR a: failed for first@x",
        ] {
            let out = log_line(raw, false).expect("a warning");
            assert!(!out.contains('@'), "{out}");
            assert!(
                !out.contains("user.name") && !out.contains("useh") && !out.contains("first"),
                "{out}"
            );
            assert!(out.contains("<email>"), "{out}");
        }
    }

    #[test]
    fn the_place_of_a_panic_has_no_home_folder() {
        for (raw, want) in [
            (
                "/home/someone/src/whinchat/crates/whinchat-gui/src/core/hub.rs:2144:9",
                "crates/whinchat-gui/src/core/hub.rs:2144",
            ),
            (
                "crates/whinchat-host/src/main.rs:181",
                "crates/whinchat-host/src/main.rs:181",
            ),
            (
                "/rustc/abcdef/library/core/src/option.rs:1:2",
                "src/option.rs:1",
            ),
            (
                "C:\\Users\\someone\\project\\crates\\x\\src\\lib.rs:3:4",
                "crates/x/src/lib.rs:3",
            ),
            (
                "/home/someone/.cargo/registry/src/index.crates.io-1949/foo-1.0/src/lib.rs:7:1",
                "src/lib.rs:7",
            ),
            ("main.rs", "main.rs"),
            ("", ""),
            ("../../../etc/passwd:1", "passwd:1"),
        ] {
            let got = location(raw);
            assert_eq!(got, want, "{raw}");
            assert!(!got.contains("someone") && !got.contains(".."), "{got}");
        }
    }

    #[test]
    fn statuses_give_a_signal_and_a_code_only() {
        assert_eq!(parse_status("signal: 31 (SIGSYS)").signal, "SIGSYS (31)");
        assert_eq!(
            parse_status("signal: 11 (SIGSEGV) (core dumped)").signal,
            "SIGSEGV (11)"
        );
        assert_eq!(parse_status("exit status: 3").exit_code, Some(3));
        assert_eq!(parse_status("exit code: -1").exit_code, Some(-1));
        let junk = parse_status("signal: ../../etc (rm -rf) exit status: x");
        assert!(junk.signal.len() <= 20 && junk.exit_code.is_none());
        assert_eq!(parse_status(""), Status::default());
        assert_eq!(parse_status("unknown"), Status::default());
    }

    #[test]
    fn a_stack_is_function_names_only() {
        let bt = "   0: whinchat_gui::core::hub::Inner::dispatch::h0123456789abcdef\n             at /home/someone/project/crates/whinchat-gui/src/core/hub.rs:2144:9\n   1: core::ops::function::FnOnce::call_once\n             at /rustc/abc/library/core/src/ops/function.rs:250:5\n  12: <alloc::boxed::Box<F> as core::ops::function::FnOnce<A>>::call_once\n   x: not a frame\n   3: path/to/../../x\n";
        let s = stack(bt, 10);
        assert_eq!(
            s,
            vec![
                "whinchat_gui::core::hub::Inner::dispatch",
                "core::ops::function::FnOnce::call_once",
                "<alloc::boxed::Box<F> as core::ops::function::FnOnce<A>>::call_once",
            ]
        );
        assert!(!s.join("").contains("someone"));
        assert_eq!(stack(bt, 1).len(), 1);
    }

    #[test]
    fn a_planted_secret_never_survives_the_log_tail() {
        // A token-shaped string, put together here so that no token-like text sits in the source.
        let bearer = format!(
            "2026-01-01T00:00:00Z  WARN whinchat::x: request failed Authorization: Bearer {}.{}.{}",
            ["ey", "JhbGciOiJIUzI1NiJ9"].concat(),
            ["ey", "JzdWIiOiIxMjM0NTY3ODkwIn0"].concat(),
            "abcdefghijklmnop"
        );
        let planted = [
            bearer.as_str(),
            "2026-01-01T00:00:00Z  WARN whinchat::x: could not reach https://chat.example.invalid/api/v1/rooms/!secretroom:chat.example.invalid/send?access_token=SECRETTOKEN123&since=5",
            "2026-01-01T00:00:00Z ERROR whinchat::x: sign-in for alice.smith@example.invalid failed",
            "2026-01-01T00:00:00Z  WARN whinchat::x: peer 203.0.113.45 and 2001:db8::1 dropped us",
            r#"2026-01-01T00:00:00Z  WARN whinchat::x: event {"body":"Hallo, das Passwort ist hunter2","sender":"Bob Example"}"#,
            "2026-01-01T00:00:00Z  WARN whinchat::x: failed text=\"meet me at noon\" body='the secret plan' subject=Lunch room=!abc:example.invalid count=3",
            "2026-01-01T00:00:00Z  WARN whinchat::x: key AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA used",
            "2026-01-01T00:00:00Z  WARN whinchat::x: talking to matrix.example.invalid failed",
            "2026-01-01T00:00:00Z DEBUG whinchat::x: this debug line is dropped entirely",
            "2026-01-01T00:00:00Z  INFO whinchat::x: so is this one",
            "\u{1b}[31m2026-01-01T00:00:00Z  WARN whinchat::x: control\u{7} characters \u{202e}vanish",
        ];
        let lines: Vec<String> = planted.iter().map(ToString::to_string).collect();
        let joined = log_tail(&lines, 40, false).join("\n");
        for secret in [
            "eyJhbGci",
            "SECRETTOKEN",
            "secretroom",
            "alice",
            "smith",
            "example.invalid",
            "203.0.113.45",
            "2001:db8",
            "hunter2",
            "Bob Example",
            "Passwort",
            "meet me",
            "secret plan",
            "Lunch",
            "!abc",
            "AAAAAAAAAA",
            "debug line",
            "so is this",
            "\u{202e}",
            "\u{7}",
        ] {
            assert!(!joined.contains(secret), "{secret:?} left in:\n{joined}");
        }
        // What is useful stays: the level, the target, a number.
        assert!(joined.contains("WARN whinchat::x"), "{joined}");
        assert!(joined.contains("count=3"), "{joined}");
        assert_eq!(log_tail(&lines, 2, false).len(), 2);
    }

    #[test]
    fn host_names_stay_only_when_asked_for() {
        let line = "2026-01-01T00:00:00Z  WARN whinchat::x: connect to talk.example.invalid failed in crates/a/src/main.rs";
        let off = log_line(line, false).unwrap();
        assert!(
            !off.contains("talk.example.invalid") && off.contains("<host>"),
            "{off}"
        );
        assert!(off.contains("main.rs"), "a file name is not a host: {off}");
        let on = log_line(line, true).unwrap();
        assert!(on.contains("talk.example.invalid"), "{on}");
        // Addresses lose their query even then.
        let url = "2026-01-01T00:00:00Z  WARN x: GET https://talk.example.invalid/ocs/v2/user?token=abc&u=bob";
        let on = log_line(url, true).unwrap();
        assert!(!on.contains("token") && !on.contains("bob"), "{on}");
    }

    #[test]
    fn short_and_component_are_total() {
        assert_eq!(short("a\u{0}b\n\tc\u{202e}d", 10), "a b c d");
        assert_eq!(short(&"x".repeat(1000), 5), "xxxxx");
        assert_eq!(component("host:talk"), "host:talk");
        for bad in ["", "Host:Talk", "a b", "../x", &"a".repeat(40)] {
            assert_eq!(component(bad), "unknown", "{bad}");
        }
    }
}
