//! What the loopback listener of a single sign-on accepts: the head of one
//! HTTP request, judged without any I/O (so it can be tested and fuzzed).
//!
//! The homeserver sends the browser back to
//! `http://127.0.0.1:<port>/sso/<nonce>?loginToken=<token>`. Only a `GET`
//! of exactly that path with the right `Host` header and a token is a
//! callback; everything else (another page, another method, a wrong nonce, a
//! foreign `Host` as in DNS rebinding) is turned away.

/// The most bytes of a request head that are read.
pub const MAX_HEAD: usize = 8192;
/// The longest request target taken (a login token is a few hundred bytes).
const MAX_TARGET: usize = 4096;
/// The path prefix of the callback; the nonce follows.
pub const PATH_PREFIX: &str = "/sso/";

/// What a request head is.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The callback: the address the browser arrived at, with the token in
    /// its query. A secret: it is passed to the backend and nowhere else.
    Callback(String),
    /// The callback of our page, but without a login token (the person or the
    /// provider refused).
    Denied,
    /// Not the callback; answered with 404 and ignored.
    Reject,
}

fn same(a: &str, b: &str) -> bool {
    // (Constant time in the length of `a`: the nonce is the secret here.)
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Judges the head (the bytes up to the empty line) of a request that
/// arrived on `127.0.0.1:port`, for the sign-in that expects `nonce`.
#[must_use]
pub fn judge(head: &[u8], port: u16, nonce: &str) -> Verdict {
    if head.len() > MAX_HEAD || !head.is_ascii() {
        return Verdict::Reject;
    }
    let Ok(text) = std::str::from_utf8(head) else {
        return Verdict::Reject;
    };
    let mut lines = text.split("\r\n");
    let Some(line) = lines.next() else {
        return Verdict::Reject;
    };
    let mut parts = line.split(' ');
    let (Some("GET"), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Verdict::Reject;
    };
    if !(version == "HTTP/1.1" || version == "HTTP/1.0")
        || target.len() > MAX_TARGET
        || !target.starts_with('/')
        || target.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'#')
    {
        return Verdict::Reject;
    }
    // The Host header, once and exactly ours.
    let mut hosts = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim());
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return Verdict::Reject;
    };
    if host != format!("127.0.0.1:{port}") {
        return Verdict::Reject;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let Some(given) = path.strip_prefix(PATH_PREFIX) else {
        return Verdict::Reject;
    };
    if !same(given, nonce) {
        return Verdict::Reject;
    }
    let has_token = query.split('&').any(|kv| {
        kv.split_once('=')
            .is_some_and(|(k, v)| k == "loginToken" && !v.is_empty())
    });
    if has_token {
        Verdict::Callback(format!("http://127.0.0.1:{port}{target}"))
    } else {
        Verdict::Denied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: &str = "0123456789abcdef0123456789abcdef";

    fn get(target: &str, host: &str) -> Vec<u8> {
        format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: x\r\n\r\n").into_bytes()
    }

    #[test]
    fn the_callback_is_taken_with_its_token() {
        let head = get(&format!("/sso/{N}?loginToken=syt_abc"), "127.0.0.1:4000");
        assert_eq!(
            judge(&head, 4000, N),
            Verdict::Callback(format!("http://127.0.0.1:4000/sso/{N}?loginToken=syt_abc"))
        );
    }

    #[test]
    fn a_wrong_nonce_path_method_or_host_is_rejected() {
        let ok = format!("/sso/{N}?loginToken=t");
        assert_eq!(
            judge(&get("/sso/other?loginToken=t", "127.0.0.1:4000"), 4000, N),
            Verdict::Reject
        );
        assert_eq!(
            judge(&get("/?loginToken=t", "127.0.0.1:4000"), 4000, N),
            Verdict::Reject
        );
        assert_eq!(
            judge(
                &get(&format!("/sso/{N}x?loginToken=t"), "127.0.0.1:4000"),
                4000,
                N
            ),
            Verdict::Reject
        );
        // DNS rebinding: the browser sends the attacker's name as Host.
        assert_eq!(
            judge(&get(&ok, "evil.example.invalid:4000"), 4000, N),
            Verdict::Reject
        );
        assert_eq!(judge(&get(&ok, "127.0.0.1:4001"), 4000, N), Verdict::Reject);
        assert_eq!(judge(&get(&ok, "localhost:4000"), 4000, N), Verdict::Reject);
        let post = format!("POST {ok} HTTP/1.1\r\nHost: 127.0.0.1:4000\r\n\r\n");
        assert_eq!(judge(post.as_bytes(), 4000, N), Verdict::Reject);
        let head = format!("GET {ok} HTTP/1.1\r\n\r\n");
        assert_eq!(judge(head.as_bytes(), 4000, N), Verdict::Reject, "no Host");
        let twice =
            format!("GET {ok} HTTP/1.1\r\nHost: 127.0.0.1:4000\r\nHost: 127.0.0.1:4000\r\n\r\n");
        assert_eq!(judge(twice.as_bytes(), 4000, N), Verdict::Reject);
    }

    #[test]
    fn a_callback_without_a_token_is_denied() {
        for q in ["", "?", "?loginToken=", "?other=1"] {
            assert_eq!(
                judge(&get(&format!("/sso/{N}{q}"), "127.0.0.1:4000"), 4000, N),
                Verdict::Denied,
                "{q}"
            );
        }
    }

    #[test]
    fn hostile_heads_are_rejected() {
        let long = format!("/sso/{N}?loginToken={}", "a".repeat(5000));
        assert_eq!(
            judge(&get(&long, "127.0.0.1:4000"), 4000, N),
            Verdict::Reject
        );
        for bad in [
            &b""[..],
            b"\r\n\r\n",
            b"GET\r\n\r\n",
            b"GET / HTTP/1.1 extra\r\nHost: 127.0.0.1:4000\r\n\r\n",
            b"GET /sso/x\x00 HTTP/1.1\r\nHost: 127.0.0.1:4000\r\n\r\n",
            b"GET //evil.example.invalid/ HTTP/1.1\r\nHost: 127.0.0.1:4000\r\n\r\n",
            b"GET /sso/\xff\xfe HTTP/1.1\r\nHost: 127.0.0.1:4000\r\n\r\n",
            b"GET http://127.0.0.1:4000/sso/x HTTP/1.1\r\nHost: 127.0.0.1:4000\r\n\r\n",
        ] {
            assert_eq!(judge(bad, 4000, N), Verdict::Reject, "{bad:?}");
        }
        assert_eq!(judge(&vec![b'a'; MAX_HEAD + 1], 4000, N), Verdict::Reject);
        // A fragment is never sent by a browser; one in the target is junk.
        let frag = get(&format!("/sso/{N}?loginToken=t#x"), "127.0.0.1:4000");
        assert_eq!(judge(&frag, 4000, N), Verdict::Reject);
    }
}
