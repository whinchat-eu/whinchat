// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Taking secrets and personal data out of log text.
//!
//! Two passes over every line. The structured pass finds the JSON in the
//! line (a request or reply body, a header map) and redacts fields by name:
//! any key that names a token, secret or password (`access_token`,
//! `refreshToken`, `skypetoken`, `Authorization`, `client_secret`, `sig`…),
//! however it is cased or punctuated, and JSON carried as a string inside
//! it. The pattern pass then catches what isn't parsable JSON: header
//! lines, bearer and Skype tokens, JWTs, refresh tokens, cookies, token and
//! signature parameters in addresses and forms, meeting passcodes, sharing
//! links, truncated bodies, long opaque runs.
//!
//! [`Level::Secrets`] is what every log writer applies ([`Scrubbed`]): no
//! log the app writes holds a credential. [`Level::Personal`] also hides what
//! identifies people (names, e-mail addresses and UPNs, phone numbers,
//! message text and subjects); the app's log file uses it ([`Masked`]), and the
//! logs a report takes go further still (the report masks).

use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// How much a line loses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Credentials only: tokens, secrets, passwords, signatures, cookies,
    /// passcodes and sharing links.
    Secrets,
    /// Credentials, and what identifies people.
    Personal,
}

const REDACTED: &str = "<redacted>";
const HIDDEN: &str = "<hidden>";
/// JSON values looked for in one line, at most (a line full of unmatched
/// braces costs no more than this many parse attempts).
const MAX_JSON_STARTS: usize = 64;

/// A JSON key as compared: lower case, without `_`, `-` and `.`
/// ("`access_token`", "accessToken" and "Access-Token" are one key).
fn norm(key: &str) -> String {
    key.chars()
        .filter(|c| !matches!(c, '_' | '-' | '.'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Keys whose value is a credential, besides every `…token`, `…secret` and
/// `…password` key.
const SECRET_KEYS: &[&str] = &[
    "authorization",
    "proxyauthorization",
    "cookie",
    "setcookie",
    "passwd",
    "pwd",
    "passcode",
    "meetingpasscode",
    "assertion",
    "clientassertion",
    "sig",
    "signature",
    "tempauth",
    "apikey",
    "authkey",
    "accesskey",
    "privatekey",
    "sharedaccesskey",
    "subscriptionkey",
    "otc",
    "credential",
    "credentials",
    // OAuth's device flow: the device code polls for the tokens, the
    // user code signs the device in.
    "devicecode",
    "usercode",
    // An HLS key as the app names it (live_stream::Stream).
    "decryptionkeyvalue",
    // Matrix's key backup; TDLib's database key and the app's API hash.
    "recoverykey",
    "databaseencryptionkey",
    "apihash",
];

/// Keys whose whole value goes, however short its strings: an HLS stream's
/// `decryptionKey` (`{"id", "value"}`, the key is 24 characters).
const SECRET_OBJECT_KEYS: &[&str] = &["decryptionkey"];

fn is_secret_key(n: &str) -> bool {
    n.ends_with("token")
        || n.ends_with("secret")
        || n.ends_with("password")
        || n.ends_with("passphrase")
        // PKCE's code_verifier.
        || n.ends_with("verifier")
        || SECRET_KEYS.contains(&n)
}

/// Keys whose value identifies a person or is what they wrote.
const PERSONAL_KEYS: &[&str] = &[
    "displayname",
    "imdisplayname",
    "fromdisplaynameinternal",
    "givenname",
    "surname",
    "userprincipalname",
    "upn",
    "mail",
    "email",
    "emailaddress",
    "smtpaddress",
    "phone",
    "phonenumber",
    "mobilephone",
    "businessphones",
    "homephones",
    "telephonenumber",
    "content",
    "body",
    "text",
    "richtext",
    "messagetext",
    "preview",
    "subject",
    "topic",
    "threadtopic",
];

/// Redact `v` in place; whether anything changed.
fn redact_value(v: &mut Value, level: Level) -> bool {
    match v {
        Value::Object(map) => {
            let mut changed = false;
            for (k, val) in map.iter_mut() {
                let n = norm(k);
                if SECRET_OBJECT_KEYS.contains(&n.as_str()) {
                    changed |= strings_to(val, REDACTED);
                } else if is_secret_key(&n) {
                    changed |= redact_secret(val, level);
                } else if n == "code" {
                    // An OAuth code, not an error code ("Forbidden",
                    // "InvalidAuthenticationToken").
                    if val.as_str().is_some_and(|s| s.len() > 64) {
                        *val = Value::String(REDACTED.into());
                        changed = true;
                    }
                } else if level == Level::Personal && PERSONAL_KEYS.contains(&n.as_str()) {
                    changed |= hide_all(val);
                } else {
                    changed |= redact_value(val, level);
                }
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= redact_value(item, level);
            }
            changed
        }
        // JSON carried as a string (a body logged inside another).
        Value::String(s) if s.len() > 1 && (s.starts_with('{') || s.starts_with('[')) => {
            let Ok(mut inner) = serde_json::from_str::<Value>(s) else {
                return false;
            };
            if !redact_value(&mut inner, level) {
                return false;
            }
            *s = inner.to_string();
            true
        }
        _ => false,
    }
}

/// A credential field's value: strings go; an object or list is looked into
/// (`"skypeToken": {"skypetoken": "…", "expiresIn": 86399, "skypeid": "…"}`
/// keeps its expiry and Skype ID): its credential fields go by name, and
/// any other opaque string long enough to be a credential goes too;
/// numbers and booleans aren't secrets.
fn redact_secret(v: &mut Value, level: Level) -> bool {
    match v {
        Value::String(s) if s != REDACTED => {
            *s = REDACTED.into();
            true
        }
        Value::Object(_) | Value::Array(_) => {
            let changed = redact_value(v, level);
            opaque_strings_to(v, REDACTED) | changed
        }
        _ => false,
    }
}

/// Strings of 32 characters or more without spaces (a token's shape), in
/// a credential field's object.
fn opaque_strings_to(v: &mut Value, with: &str) -> bool {
    match v {
        Value::String(s) if s.len() >= 32 && !s.contains(char::is_whitespace) => {
            *s = with.into();
            true
        }
        Value::Object(map) => map
            .values_mut()
            .fold(false, |c, val| opaque_strings_to(val, with) | c),
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |c, val| opaque_strings_to(val, with) | c),
        _ => false,
    }
}

/// A personal field's value: every string in it is hidden.
fn hide_all(v: &mut Value) -> bool {
    strings_to(v, HIDDEN)
}

fn strings_to(v: &mut Value, with: &str) -> bool {
    match v {
        Value::String(s) if s != with && !s.is_empty() => {
            *s = with.into();
            true
        }
        Value::Object(map) => map
            .values_mut()
            .fold(false, |c, val| strings_to(val, with) | c),
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |c, val| strings_to(val, with) | c),
        _ => false,
    }
}

/// The JSON values in `text`, redacted; None when nothing changed.
fn redact_json_in(text: &str, level: Level) -> Option<String> {
    if !text.contains(['{', '[']) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut starts = 0;
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'{' | b'[') && starts < MAX_JSON_STARTS {
            starts += 1;
            // (`{` and `[` are ASCII, so `i` is on a character boundary.)
            let mut values = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
            if let Some(Ok(mut v)) = values.next()
                && (v.is_object() || v.is_array())
            {
                let end = i + values.byte_offset();
                if redact_value(&mut v, level) {
                    out.push_str(&text[copied..i]);
                    out.push_str(&v.to_string());
                    copied = end;
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    (copied > 0).then(|| {
        out.push_str(&text[copied..]);
        out
    })
}

fn compile(list: Vec<(String, &'static str)>) -> Vec<(Regex, &'static str)> {
    list.into_iter()
        .map(|(p, r)| (Regex::new(&p).expect("redaction pattern"), r))
        .collect()
}

fn apply(res: &[(Regex, &'static str)], text: String) -> String {
    let mut out = text;
    for (re, with) in res {
        if re.is_match(&out) {
            out = re.replace_all(&out, *with).into_owned();
        }
    }
    out
}

/// The credential patterns, in order.
fn secret_patterns() -> &'static [(Regex, &'static str)] {
    static RES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RES.get_or_init(|| {
        // Address, fragment and form parameters that carry a credential.
        // Any `…token`, `…secret` or `…verifier` (`driveAccessToken`,
        // `proofToken`, `code_verifier`) and the OAuth device and user codes.
        const PARAMS: &str = "[a-z0-9_]*token|[a-z0-9_]*secret|[a-z0-9_]*verifier|device_?code|user_?code|code|client_?assertion|assertion|password|passwd|pwd|passcode|sig|signature|tempauth|key|api_?key|auth_?key|otc";
        // JSON keys that carry one (any `…token`, `…secret`, `…password`).
        const KEYS: &str = "[a-z0-9_.-]*token|[a-z0-9_.-]*secret|[a-z0-9_.-]*password|[a-z0-9_.-]*verifier|device_?code|user_?code|passwd|pwd|passcode|meeting_?passcode|authorization|proxy-authorization|cookie|set-cookie|assertion|client_?assertion|sig|signature|tempauth|api_?key|auth_?key|access_?key|otc|credentials?|[a-z0-9_.-]*passphrase|recovery_?key|database_?encryption_?key|api_?hash";
        compile(vec![
            // Headers and their values, to the end of the value: a quoted
            // value to its closing quote (escaped quotes inside it, anything stuck
            // to it and a cookie's `; more=…` after it included), any other to the
            // end of the line (quotes inside it included: `session="…"`).
            (
                r#"(?i)\b(authorization|proxy-authorization|authentication|x-skypetoken|cookie|set-cookie|x-ms-auth[a-z-]*)(\s*[:=]\s*)(?:"(?:[^"\\\r\n]|\\.)*"[^\s;]*(?:\s*;[^\r\n]*)?|[^\r\n]+)"#.into(),
                "$1$2<redacted>",
            ),
            (
                r"(?i)\b(bearer)(\s+)[A-Za-z0-9._~+/=%!*$-]{4,}".into(),
                "$1$2<token>",
            ),
            (
                r"(?i)\b(skype_token|skypetoken)([\s=:]+)[A-Za-z0-9._~+/=%!*$-]{20,}".into(),
                "$1$2<token>",
            ),
            // JSON fields (also in bodies cut short, which don't parse),
            // and their Rust Debug form (`"key": String("…")`).
            (
                format!(r#"(?i)"({KEYS})"(\s*:\s*)"(?:[^"\\]|\\.)*""#),
                "\"$1\"$2\"<redacted>\"",
            ),
            (
                format!(r#"(?i)"({KEYS})"(\s*:\s*)String\("(?:[^"\\]|\\.)*"\)"#),
                "\"$1\"$2String(\"<redacted>\")",
            ),
            // The user and password of an address (`https://user:pass@host`: a
            // proxy setting), an environment assignment of a proxy, and a
            // private key block pasted into a log.
            (
                r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]*@".into(),
                "$1<redacted>@",
            ),
            (
                r"(?i)\b((?:https?|all)_proxy\s*=\s*)\S+".into(),
                "$1<redacted>",
            ),
            (
                r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----[A-Za-z0-9+/=\s]*(?:-----END [A-Z ]*PRIVATE KEY-----)?".into(),
                "<private key>",
            ),
            // The same inside JSON carried as a string (\"key\":\"…\").
            (
                format!(r#"(?i)\\"({KEYS})\\"(\s*:\s*)\\"(?:[^"\\]|\\[^"])*\\""#),
                r#"\"$1\"$2\"<redacted>\""#,
            ),
            // An HLS stream's key, in a body cut short (`"decryptionKey":
            // {"id": …, "value": "…"}`), and the parsed stream's Debug
            // form (`decryption_key_value: "…"`).
            (
                r#"(?i)("decryption_?key"\s*:\s*\{[^{}]*?"value"\s*:\s*)"(?:[^"\\]|\\.)*"?"#.into(),
                "$1\"<redacted>\"",
            ),
            // Rust Debug fields that hold a credential the patterns above
            // don't name.
            (
                r#"(?i)\b(decryption_key_value|code_verifier|device_code|user_code)(\s*:\s*)"(?:[^"\\]|\\.)*""#.into(),
                "$1$2\"<redacted>\"",
            ),
            // A quoted value of a credential key without quotes around the key: a
            // tracing field (`password="…"`) or a struct's Debug form
            // (`access_token: "…"`, `refresh_token: Some("…")`).
            (
                format!(r#"(?i)\b({KEYS})(\s*[:=]\s*)(Some\()?"(?:[^"\\]|\\.)*""#),
                "$1$2$3\"<redacted>\"",
            ),
            // A Matrix token on its own: Synapse's access and refresh tokens
            // (`syt_<user>_<random>_<check>`, `syr_…`) and the authentication
            // service's access, refresh and compatibility tokens (`mat_`, `mar_`,
            // `mct_`, `mcr_`).
            (r"\b(?:sy[tr]|ma[tr]|mc[tr])_[A-Za-z0-9_]{10,}".into(), "<token>"),
            // An OAuth code; an error code ("Forbidden") stays.
            (
                r#"(?i)"code"(\s*:\s*)"[^"\\]{65,}""#.into(),
                "\"code\"$1\"<redacted>\"",
            ),
            (
                format!(r#"(?i)([?&#;]|\b)({PARAMS})=[^&#\s"'<>]+"#),
                "$1$2=<redacted>",
            ),
            // Short query parameters that are credentials in Microsoft's
            // links: a meeting's passcode (teams.microsoft.com/meet/<id>?p=),
            // a sharing link's token (SharePoint's ?e=, ?share=).
            (
                r#"([?&])(e|p|share)=[^&#\s"'<>]+"#.into(),
                "$1$2=<redacted>",
            ),
            // Sharing links whose path is the credential: SharePoint's and
            // OneDrive's /:w:/g/… and /:b:/s/… links, OneDrive's 1drv.ms.
            (
                r#"(?i)(https?://[^\s/"'<>]+/:[a-z]:/[a-z])/[^\s?#"'<>]+"#.into(),
                "$1/<link>",
            ),
            (
                r#"(?i)(https?://1drv\.ms/[a-z])/[^\s?#"'<>]+"#.into(),
                "$1/<link>",
            ),
            // JWTs (three parts) and JWEs (five: a personal account's
            // service tokens).
            (
                r"eyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]*){1,4}".into(),
                "<token>",
            ),
            // Entra refresh tokens, Microsoft accounts' refresh tokens and
            // opaque access tokens.
            (r"\b[01]\.A[A-Za-z0-9_.-]{40,}".into(), "<token>"),
            (
                r"\bM\.C\d+_[A-Za-z0-9]+\.[A-Za-z0-9!*$_.-]{20,}".into(),
                "<token>",
            ),
            (r"\bEw[A-Za-z0-9+/]{100,}={0,2}".into(), "<token>"),
            // SDP's media keys (SDES `a=crypto:… inline:<key>|2^31`) and ICE
            // passwords (`a=ice-pwd:<pwd>`), also in an SDP carried JSON
            // escaped (its line ends as the characters `\r\n`).
            (r#"\b(inline:)[^|\s"'\\]+"#.into(), "$1<redacted>"),
            (r#"(a=ice-pwd:)[^\s"'\\]+"#.into(), "$1<redacted>"),
            // Any long opaque run (not across '/': long paths stay
            // readable).
            (r"[A-Za-z0-9+_.%=-]{200,}".into(), "<long value>"),
        ])
    })
}

/// The patterns for what identifies people, in order.
fn personal_patterns() -> &'static [(Regex, &'static str)] {
    static RES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RES.get_or_init(|| {
        compile(vec![
            // Personal JSON fields in bodies cut short.
            (
                r#"(?i)"(displayName|imDisplayName|fromDisplayNameInternal|givenName|surname|userPrincipalName|upn|mail|email|emailAddress|smtpAddress|phone|phoneNumber|mobilePhone|telephoneNumber|content|body|text|richText|messageText|preview|subject|topic|threadTopic)"(\s*:\s*)"(?:[^"\\]|\\.)*""#.into(),
                "\"$1\"$2\"<hidden>\"",
            ),
            // A OneDrive or SharePoint personal site's owner
            // (/personal/first_last_contoso_com/).
            (r"(?i)(/personal/)[A-Za-z0-9_.-]+".into(), "$1<user>"),
            // Phone numbers: international, (555) 010-2030, 555-010-2030.
            (
                r"\+\d[\d\s().-]{7,}\d|\(\d{3}\)\s?\d{3}[-.\s]\d{4}|\b\d{3}[-.\s]\d{3}[-.\s]\d{4}\b".into(),
                "<number>",
            ),
        ])
    })
}

/// E-mail addresses and UPNs; Teams' thread and space ids
/// (`19:…@thread.v2`, `…@unq.gbl.spaces`) aren't addresses and stay.
fn mask_emails(text: String) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,})")
            .expect("e-mail pattern")
    });
    if !text.contains('@') {
        return text;
    }
    re.replace_all(&text, |c: &Captures| {
        let domain = c[1].to_ascii_lowercase();
        if domain.starts_with("thread.") || domain.starts_with("unq.gbl.") || domain == "p2p" {
            c[0].to_string()
        } else {
            "<email>".to_string()
        }
    })
    .into_owned()
}

/// `text` with what `level` covers taken out.
pub fn redact(text: &str, level: Level) -> String {
    let structured = redact_json_in(text, level).unwrap_or_else(|| text.to_string());
    let out = apply(secret_patterns(), structured);
    match level {
        Level::Secrets => out,
        Level::Personal => mask_emails(apply(personal_patterns(), out)),
    }
}

/// Credentials taken out of log text ([`Level::Secrets`]). The app's log writers
/// ([`Scrubbed`], [`Masked`]) apply this to every event before it is
/// written, so logs never hold a token.
pub fn scrub_secrets(text: &str) -> String {
    redact(text, Level::Secrets)
}

/// Credentials and what identifies people taken out of log text
/// ([`Level::Personal`]).
pub fn mask_personal(text: &str) -> String {
    redact(text, Level::Personal)
}

/// `text` with server names and addresses taken out: the host of every
/// address with a scheme, bare host names with a known top-level shape
/// (`name.example.com`) and IPv4 addresses. For the support bundle, which
/// names no server unless the person asks for it.
pub fn mask_hosts(text: &str) -> String {
    static RES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let res = RES.get_or_init(|| {
        compile(vec![
            (r"(?i)\b([a-z][a-z0-9+.-]*://)(?:[^/\s@]*@)?(?:\[[0-9a-f:.]+\]|[^/\s:?#]+)".into(), "$1<host>"),
            (r"\b\d{1,3}(?:\.\d{1,3}){3}\b".into(), "<host>"),
            // IPv6: bracketed, or written with `::` (a time such as 12:34:56 has none).
            (r"\[[0-9A-Fa-f:.]{2,}\]".into(), "<host>"),
            (
                r"(?i)\b[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6}::(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6})?".into(),
                "<host>",
            ),
            (
                r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+(?:com|net|org|eu|de|fr|io|dev|app|info|biz|edu|gov|int|local|lan|internal|corp|home|test|invalid|example|cloud|chat)\b".into(),
                "<host>",
            ),
        ])
    });
    apply(res, text.to_string())
}

/// A log writer factory whose writers take credentials out of each event
/// ([`scrub_secrets`]) before the wrapped writer sees it: for the terminal
/// (stderr) and any in-app log view.
pub struct Scrubbed<M>(pub M);

/// A log writer factory whose writers also take out what identifies people
/// ([`mask_personal`]): for log files kept on disk.
pub struct Masked<M>(pub M);

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> tracing_subscriber::fmt::MakeWriter<'a>
    for Scrubbed<M>
{
    type Writer = ScrubWriter<'a, M>;
    fn make_writer(&'a self) -> Self::Writer {
        ScrubWriter::new(&self.0, Level::Secrets)
    }
}

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> tracing_subscriber::fmt::MakeWriter<'a>
    for Masked<M>
{
    type Writer = ScrubWriter<'a, M>;
    fn make_writer(&'a self) -> Self::Writer {
        ScrubWriter::new(&self.0, Level::Personal)
    }
}

/// A log writer factory at a level chosen at run time.
pub struct Redacting<M>(pub Level, pub M);

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> tracing_subscriber::fmt::MakeWriter<'a>
    for Redacting<M>
{
    type Writer = ScrubWriter<'a, M>;
    fn make_writer(&'a self) -> Self::Writer {
        ScrubWriter::new(&self.1, self.0)
    }
}

/// One event's writer: collects the event, redacts it, and only then asks
/// the wrapped factory for its writer (for a log file, the file's lock) to
/// write it in one piece: the redaction, the slow part, runs outside the
/// lock, so threads logging at once don't wait on each other's patterns.
pub struct ScrubWriter<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> {
    make: &'a M,
    buf: Vec<u8>,
    level: Level,
}

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> ScrubWriter<'a, M> {
    fn new(make: &'a M, level: Level) -> Self {
        Self {
            make,
            buf: Vec::new(),
            level,
        }
    }

    fn emit(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        if self.buf.is_empty() {
            return Ok(());
        }
        let text = redact(&String::from_utf8_lossy(&self.buf), self.level);
        self.buf.clear();
        let mut inner = self.make.make_writer();
        inner.write_all(text.as_bytes())?;
        inner.flush()
    }
}

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> std::io::Write for ScrubWriter<'a, M> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        // Whole events only: a token split across two writes is caught
        // when the event is complete (on drop).
        Ok(())
    }
}

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> Drop for ScrubWriter<'a, M> {
    fn drop(&mut self) {
        let _ = self.emit();
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn gone(line: &str, level: Level, markers: &[&str]) -> String {
        let out = redact(line, level);
        for m in markers {
            assert!(!out.contains(m), "{m} left in {out}");
        }
        out
    }

    #[test]
    fn quoted_secret_fields_of_tracing_and_debug_go() {
        // A tracing field (`password = ?p`), a struct's Debug form and an Option in it.
        let out = gone(
            r#"sign-in failed: password="SECRETa" Session { access_token: "SECRETb", refresh_token: Some("SECRETc"), user: "@demo:example.invalid" }"#,
            Level::Secrets,
            &["SECRET"],
        );
        assert!(out.contains("user: \"@demo:example.invalid\""), "{out}");
        // A Synapse access token on its own.
        gone(
            "token syt_ZGVtbw_SECRETdSECRETd_1a2b3c rejected",
            Level::Secrets,
            &["SECRET"],
        );
    }

    #[test]
    fn matrix_tokens_of_every_server_kind_and_store_keys_go() {
        // Synapse's refresh token; the authentication service's access, refresh and
        // compatibility tokens (what a password sign-in gets on such a homeserver).
        gone(
            "syr_ZGVtbw_SECRETaSECRETa_1a2b3c mat_SECRETbSECRETbSECRETb_1a2b3c mar_SECRETcSECRETc_1a2b3c mct_SECRETdSECRETd_1a2b3c mcr_SECRETeSECRETe_1a2b3c",
            Level::Secrets,
            &["SECRET"],
        );
        // A store passphrase, a recovery key and TDLib's database key and API hash, as
        // JSON and as a struct's Debug form.
        let out = gone(
            r#"{"@type":"setTdlibParameters","database_encryption_key":"SECRETf","api_hash":"SECRETg","api_id":1} Keys { store_passphrase: "SECRETh", recovery_key: "SECRETi", passphrase: "SECRETj" }"#,
            Level::Secrets,
            &["SECRET"],
        );
        assert!(out.contains(r#""api_id":1"#), "{out}");
    }

    #[test]
    fn secret_json_fields_go_by_name_however_they_are_spelled() {
        let line = r#"INFO reply {"accessToken":"SECRETa","refresh_token":"SECRETb","id_token":"SECRETc","skypeToken":{"skypetoken":"SECRETd","expiresIn":86399,"skypeid":"live:.cid.ca27","value":"SECRETopaqueVALUExxxxxxxxxxxxxxxxxxxxxx"},"Client-Secret":"SECRETe","nested":[{"Authorization":"Basic SECRETf"}],"trouterToken":"SECRETg","password":"SECRETh","tokenType":"Bearer","expires_in":3599}"#;
        let out = gone(line, Level::Secrets, &["SECRET"]);
        // What isn't a credential stays: the expiry, the Skype ID, the token type.
        assert!(
            out.contains("86399")
                && out.contains("live:.cid.ca27")
                && out.contains("\"tokenType\":\"Bearer\"")
        );
        assert!(out.starts_with("INFO reply {"));
    }

    /// An HLS stream's decryption key, PKCE's `code_verifier` and the device
    /// flow's codes go in JSON (whole or cut short), form bodies and Debug
    /// output; the key's neighbours stay.
    #[test]
    fn hls_keys_verifiers_and_device_codes_go() {
        for line in [
            r#"INFO stream {"url":"https://x.example/a.m3u8","decryptionKey":{"id":"k1","value":"SECRETshortKEY+24chars=="}}"#,
            r#"INFO cut {"url":"https://x.example/a.m3u8","decryptionKey":{"id":"k1","value":"SECRETshortKEY"#,
            r#"INFO cut {"decryptionKey": {"id": "k1", "value": "SECRETa"}, "more": "#,
            r#"DEBUG Stream { url: "https://x.example/a.m3u8", decryption_key_id: "k1", decryption_key_value: "SECRETa" }"#,
            r#"INFO {"decryption_key_value":"SECRETa"}"#,
            r#"INFO body {"code_verifier":"SECRETa","codeVerifier":"SECRETb","device_code":"SECRETc","deviceCode":"SECRETd","user_code":"SECRETe"}"#,
            r#"INFO cut {"code_verifier":"SECRETa","device_code":"SECRETc","x":"#,
            "POST body grant_type=urn:ietf:params:oauth:grant-type:device_code&device_code=SECRETa&client_id=abc",
            "POST body code=abc&code_verifier=SECRETa&redirect_uri=https://x.example/",
            r#"DEBUG Pkce { code_verifier: "SECRETa", device_code: "SECRETb", user_code: "SECRETc" }"#,
        ] {
            let out = gone(line, Level::Secrets, &["SECRET"]);
            assert!(out.contains("<redacted>"), "{out}");
        }
        let out = gone(
            r#"INFO stream {"url":"https://x.example/a.m3u8","decryptionKey":{"id":"k1","value":"SECRETa"}}"#,
            Level::Secrets,
            &["SECRET"],
        );
        assert!(out.contains("https://x.example/a.m3u8"), "{out}");
        let out = gone(
            "POST body code=abc&code_verifier=SECRETa&client_id=abc",
            Level::Secrets,
            &["SECRET"],
        );
        assert!(out.contains("client_id=abc"), "{out}");
    }

    /// Quoted header values go whole (review H13.1: the value used to end
    /// at its first quote, leaving the rest of a cookie in the log).
    #[test]
    fn quoted_header_values_go_whole() {
        for (line, keep) in [
            (r#"Cookie: session="SECRETa"; other=SECRETb"#, ""),
            (r#"cookie: "SECRETa SECRETb""#, ""),
            (r#"Set-Cookie: "SECRETa"; Path=/; x=SECRETb"#, ""),
            (
                r#"authorization="Bearer SECRETa \"SECRETb\"" status=200"#,
                "status=200",
            ),
            (r#"x-ms-auth-token: "SECRETa"SECRETb"#, ""),
            (r"Authentication: skypetoken=SECRETa", ""),
            (r#"Authorization: Basic "SECRETa":SECRETb"#, ""),
            ("cookie=SECRETa\nnext line stays", "next line stays"),
        ] {
            let out = gone(line, Level::Secrets, &["SECRET"]);
            assert!(out.contains("<redacted>"), "{out}");
            assert!(out.contains(keep), "{out}");
        }
    }

    /// Parameters whose names end in token, secret or verifier go, however
    /// they are compounded (review M-07.3); error codes and page sizes stay.
    #[test]
    fn compound_credential_parameters_go() {
        let out = gone(
            "GET https://x.example/a?driveAccessToken=SECRETa&proofToken=SECRETb&code_verifier=SECRETc&device_code=SECRETd&client_secret=SECRETe&$top=50&errorcode=403",
            Level::Secrets,
            &["SECRET"],
        );
        assert!(
            out.contains("$top=50") && out.contains("errorcode=403"),
            "{out}"
        );
    }

    /// SDP's media keys and ICE passwords go, raw and JSON escaped; the
    /// rest of the SDP stays.
    #[test]
    fn sdp_media_keys_and_ice_passwords_go() {
        let sdp = "v=0\r\na=ice-ufrag:Ufrag\r\na=ice-pwd:SECRETpwd+/x\r\na=crypto:2 AES_CM_128_HMAC_SHA1_80 inline:SECRETkey+/AbC0123==|2^31\r\nm=audio 9 RTP/SAVP 0\r\n";
        let out = gone(&format!("DEBUG offer {sdp}"), Level::Secrets, &["SECRET"]);
        assert!(
            out.contains("a=ice-ufrag:Ufrag")
                && out.contains("a=ice-pwd:<redacted>")
                && out.contains("inline:<redacted>|2^31")
                && out.contains("m=audio 9 RTP/SAVP 0"),
            "{out}"
        );
        // Escaped inside a JSON body (`\r\n` as backslash-r backslash-n).
        let body = serde_json::json!({ "sdp": sdp, "callId": "c1" }).to_string();
        assert!(body.contains(r"\r\n"), "{body}");
        let out = gone(
            &format!("DEBUG Phase 2 payload: {body}"),
            Level::Secrets,
            &["SECRET"],
        );
        assert!(
            out.contains(r"a=ice-pwd:<redacted>\r\n")
                && out.contains(r"inline:<redacted>|2^31\r\n")
                && out.contains("c1"),
            "{out}"
        );
        // A key or password the line ends on, or quoted.
        gone("a=ice-pwd:SECRETa", Level::Secrets, &["SECRET"]);
        gone(
            r#"x "a=crypto:1 AES_CM_128_HMAC_SHA1_32 inline:SECRETb" y"#,
            Level::Secrets,
            &["SECRET"],
        );
    }

    #[test]
    fn oauth_codes_go_but_error_codes_stay() {
        let out = redact(
            r#"{"error":{"code":"InvalidAuthenticationToken","message":"x"},"code":"0.AXEAsecretOAUTHcodeXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX"}"#,
            Level::Secrets,
        );
        assert!(out.contains("InvalidAuthenticationToken"), "{out}");
        assert!(!out.contains("secretOAUTH"), "{out}");
    }

    #[test]
    fn bodies_cut_short_and_bodies_inside_strings_are_covered() {
        // A body cut at 2000 characters doesn't parse: the patterns catch it.
        gone(
            r#"DEBUG Phase 1 response body: {"x":1,"refreshToken":"SECRETa","clientSecret":"SECRETb","callbackToken":"SECRETc"#,
            Level::Secrets,
            &["SECRETa", "SECRETb"],
        );
        // JSON inside a JSON string.
        gone(
            r#"{"body":"{\"access_token\":\"SECRETa\",\"ok\":true}"}"#,
            Level::Secrets,
            &["SECRET"],
        );
        // Rust's Debug form of a JSON value.
        gone(
            r#"Object {"skypetoken": String("SECRETa"), "n": Number(1)}"#,
            Level::Secrets,
            &["SECRET"],
        );
        // A header map's Debug form.
        gone(
            r#"headers: {"authorization": "MSAuth1.0 usertoken=\"SECRETa\"", "x-skypetoken": "SECRETb"}"#,
            Level::Secrets,
            &["SECRET"],
        );
    }

    #[test]
    fn links_lose_their_credentials() {
        let lines = [
            // A meeting join link's passcode.
            "join https://teams.microsoft.com/meet/2345678901234?p=SECRETpass",
            "join https://teams.live.com/meet/9876543210?p=SECRETpass&anon=true",
            // SharePoint and OneDrive sharing links.
            "open https://contoso-my.sharepoint.com/:w:/g/personal/first_last_contoso_com/EaSECRETshareIdXX?e=SECRETe",
            "open https://contoso.sharepoint.com/:b:/s/Team/ESECRETshare?e=abc",
            "open https://1drv.ms/w/s!ASECRETsharelink",
            "open https://onedrive.live.com/redir?resid=ABC!1&authkey=!SECRETauthkey",
            "open https://contoso.sharepoint.com/sites/x/_layouts/15/guestaccess.aspx?share=SECRETshare",
            // Signed file addresses: SAS signatures, tempauth.
            "GET https://x.blob.core.windows.net/c/f.png?sv=2024&se=2026&sp=r&sig=SECRET%2Bsig",
            "GET https://contoso-my.sharepoint.com/_layouts/15/download.aspx?UniqueId=1&tempauth=v1.SECRETtempauth",
            // Tokens in camelCase parameters.
            "redirect https://x/#accessToken=SECRETa&refreshToken=SECRETb",
        ];
        for l in lines {
            gone(l, Level::Secrets, &["SECRET"]);
        }
    }

    #[test]
    fn personal_level_hides_people_and_what_they_wrote() {
        let line = r#"INFO roster {"participants":[{"displayName":"Rudy Example","upn":"test-account1@example.com","phone":"+1 555 010 2030"}],"message":{"content":"<p>the launch date is Friday</p>","subject":"Plans"},"id":"19:abc@thread.v2"} from first.last@contoso.com call 555-010-2030 site /personal/first_last_contoso_com/Documents"#;
        let out = gone(
            line,
            Level::Personal,
            &[
                "Rudy",
                "test-account1",
                "555",
                "launch date",
                "Plans",
                "first.last",
                "first_last",
            ],
        );
        // Thread ids aren't addresses; the shape of the line stays.
        assert!(out.contains("19:abc@thread.v2"), "{out}");
        assert!(out.starts_with("INFO roster {"), "{out}");
        // The secrets level keeps people (the terminal's log is yours).
        let secrets = redact(line, Level::Secrets);
        assert!(secrets.contains("Rudy Example"));
    }

    #[test]
    fn personal_fields_in_bodies_cut_short() {
        gone(
            r#"DEBUG body: {"from":{"user":{"displayName":"Rudy Example","email":"x@contoso.com"}},"body":{"content":"secret plans"#,
            Level::Personal,
            &["Rudy", "x@contoso.com"],
        );
    }

    #[test]
    fn plain_lines_stay_as_they_are() {
        for plain in [
            "2026-11-25T10:00:00Z  INFO Teams GET https://x.teams.microsoft.com/v1/users/ME/conversations?view=msnp24Equivalent took 120 ms",
            "WARN Authentication failed: HTTP 401",
            "INFO call ended [1, 2, 3] {not json}",
            "INFO took 1234567 ms at 2026-11-10T10:00:00.123Z",
        ] {
            assert_eq!(redact(plain, Level::Personal), plain);
        }
    }

    #[test]
    fn many_braces_cost_little() {
        let line = "{".repeat(10_000);
        assert_eq!(redact(&line, Level::Personal), line);
    }

    /// The wrapped writer (a log file's lock) is taken only to write the
    /// redacted event, not while the event is formatted or redacted.
    #[test]
    fn redaction_runs_outside_the_writers_lock() {
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tracing_subscriber::fmt::MakeWriter;
        struct Counting(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Counting {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct Make<'c>(&'c AtomicUsize, std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl<'w> MakeWriter<'w> for Make<'_> {
            type Writer = Counting;
            fn make_writer(&'w self) -> Self::Writer {
                self.0.fetch_add(1, Ordering::SeqCst);
                Counting(self.1.clone())
            }
        }
        let opened = AtomicUsize::new(0);
        let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let make = Masked(Make(&opened, out.clone()));
        {
            let mut w = make.make_writer();
            w.write_all(b"INFO Authorization: Bearer SECRET").unwrap();
            w.write_all(b"token and more\n").unwrap();
            w.flush().unwrap();
            // Formatting the event: the file isn't touched yet.
            assert_eq!(opened.load(Ordering::SeqCst), 0);
        }
        // Written once, redacted, when the event is complete.
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert!(
            !text.contains("SECRET") && text.contains("<redacted>"),
            "{text}"
        );
        // A file behind a Mutex: its lock is free while an event is being
        // collected (another thread could write meanwhile).
        let make = Masked(std::sync::Mutex::new(Vec::<u8>::new()));
        let mut w = make.make_writer();
        w.write_all(b"INFO one\n").unwrap();
        assert!(
            make.0.try_lock().is_ok(),
            "the lock is held while collecting"
        );
        drop(w);
        assert_eq!(make.0.lock().unwrap().as_slice(), b"INFO one\n");
    }

    #[test]
    fn the_file_writer_masks_people_and_the_terminal_writer_keeps_them() {
        use std::io::Write;
        use tracing_subscriber::fmt::MakeWriter;
        #[derive(Clone, Default)]
        struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let line = b"INFO signed in as test-account1@example.com with Bearer SECRETtoken\n";
        let (file, term) = (Sink::default(), Sink::default());
        {
            let f = file.clone();
            let to_file = Masked(move || f.clone());
            let mut w = to_file.make_writer();
            w.write_all(line).unwrap();
            drop(w);
            let t = term.clone();
            let to_term = Scrubbed(move || t.clone());
            let mut w = to_term.make_writer();
            w.write_all(line).unwrap();
            drop(w);
        }
        let file = String::from_utf8(file.0.lock().unwrap().clone()).unwrap();
        let term = String::from_utf8(term.0.lock().unwrap().clone()).unwrap();
        assert!(
            !file.contains("test-account1") && !file.contains("SECRET"),
            "{file}"
        );
        assert!(
            term.contains("test-account1") && !term.contains("SECRET"),
            "{term}"
        );
    }
}

#[cfg(test)]
#[path = "redact_json_edges_tests.rs"]
mod json_edges_tests;

#[cfg(test)]
mod proxy_and_host_tests {
    use super::*;

    #[test]
    fn proxy_credentials_and_private_keys_go_at_the_secrets_level() {
        let line = "connect via https://alice:hunter2@proxy.example.invalid:8443 now";
        let out = scrub_secrets(line);
        assert!(!out.contains("hunter2") && !out.contains("alice"), "{out}");
        assert!(out.contains("proxy.example.invalid"));
        let env = scrub_secrets("HTTPS_PROXY=http://u:p@x:1 https_proxy = http://y:2");
        assert!(!env.contains("u:p") && !env.contains("y:2"), "{env}");
        // Built in pieces: a test fixture must not look like a leaked key to the scanners.
        let (begin, end) = (
            format!("-----BEGIN {} KEY-----", "PRIVATE"),
            format!("-----END {} KEY-----", "PRIVATE"),
        );
        let pem = format!("a {begin}\nAAAA\nBBBB\n{end} b");
        assert_eq!(scrub_secrets(&pem), "a <private key> b");
        // Cut short: no end line.
        assert_eq!(
            scrub_secrets("-----BEGIN RSA PRIVATE KEY-----\nAAAA\nBBBB"),
            "<private key>"
        );
    }

    #[test]
    fn hosts_and_addresses_are_masked() {
        let out = mask_hosts(
            "GET https://user@chat.example.com:8448/path?x=1 from 192.0.2.7 via [2001:db8::1] and https://[2001:db8::1]:443/ and node.corp.example",
        );
        for gone in [
            "chat.example.com",
            "192.0.2.7",
            "node.corp.example",
            "2001:db8",
        ] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        assert!(out.contains("https://<host>:8448/path"));
        assert_eq!(
            mask_hosts("nothing to see, version 1.2.3"),
            "nothing to see, version 1.2.3"
        );
    }
}
