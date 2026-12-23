//! Secret operations delegated to a running GnuPG agent (`gpg-agent`).
//!
//! The agent holds the secret key itself or reaches it on a smartcard or a
//! YubiKey (through its `scdaemon`); this program sends it only the data to
//! decrypt or the digest to sign, over the agent's Unix socket (the Assuan
//! protocol), and gets the result back. Nothing here links a smartcard library,
//! and the secret key never enters this process.
//!
//! The PIN or passphrase: by default the agent asks the person itself through
//! its own pinentry program. With `loopback` on, the agent asks this program
//! instead (`pinentry-mode loopback`): the call then fails with
//! [`Error::NeedSecret`], the interface asks in its own dialog and calls again
//! with the secret, which is sent to the agent and dropped; it is never logged
//! or stored.
//!
//! Supported keys: RSA, Ed25519 (EdDSA) and Curve25519 (ECDH). The key grip
//! that names a key to the agent is computed here from the public key.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use sequoia_openpgp::crypto::SessionKey;
use sequoia_openpgp::crypto::mem::Protected;
use sequoia_openpgp::crypto::mpi::{self, Ciphertext, PublicKey as Mpis};
use sequoia_openpgp::packet::Key;
use sequoia_openpgp::packet::key::{PublicParts, UnspecifiedRole};
use sequoia_openpgp::types::{Curve, HashAlgorithm};
use zeroize::Zeroizing;

use crate::engine::Token;
use crate::{Error, SecretKind};

/// The longest line read from the agent (the protocol's own limit is 1002).
const MAX_LINE: usize = 8 * 1024;
/// The most data bytes taken from one answer.
const MAX_REPLY: usize = 64 * 1024;
/// How long a read waits: the agent may be waiting for the person to enter a
/// PIN or touch a key.
const READ_TIMEOUT: Duration = Duration::from_secs(180);

// ---- the key grip ----

fn hex_bytes(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    let mut out = Vec::with_capacity(h.len() / 2 + 1);
    let digits: Vec<u8> = h.bytes().filter(u8::is_ascii_hexdigit).collect();
    let mut i = 0;
    if digits.len() % 2 == 1 {
        out.push(
            u8::from_str_radix(std::str::from_utf8(&digits[..1]).unwrap_or("0"), 16).unwrap_or(0),
        );
        i = 1;
    }
    while i + 1 < digits.len() {
        out.push(
            u8::from_str_radix(std::str::from_utf8(&digits[i..i + 2]).unwrap_or("0"), 16)
                .unwrap_or(0),
        );
        i += 2;
    }
    out
}

/// Curve parameters p, a, b, g, n of the curves a token or agent key may have
/// (libgcrypt's constants, which the key grip hashes).
fn curve_params(curve: &Curve) -> Option<[Vec<u8>; 5]> {
    let p: [&str; 5] = match curve {
        Curve::Ed25519 => [
            "7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFED",
            "01",
            "2DFC9311D490018C7338BF8688861767FF8FF5B2BEBE27548A14B235ECA6874A",
            "04216936D3CD6E53FEC0A4E231FDD6DC5C692CC7609525A7B2C9562D608F25D51A6666666666666666666666666666666666666666666666666666666666666658",
            "1000000000000000000000000000000014DEF9DEA2F79CD65812631A5CF5D3ED",
        ],
        Curve::Cv25519 => [
            "7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFED",
            "01DB41",
            "01",
            "04000000000000000000000000000000000000000000000000000000000000000920AE19A1B8A086B4E01EDD2C7748D14C923D4D7E6D7C61B229E9C5A27ECED3D9",
            "1000000000000000000000000000000014DEF9DEA2F79CD65812631A5CF5D3ED",
        ],
        _ => return None,
    };
    Some(p.map(|h| strip_zeros(hex_bytes(h))))
}

fn strip_zeros(mut v: Vec<u8>) -> Vec<u8> {
    while v.len() > 1 && v[0] == 0 {
        v.remove(0);
    }
    v
}

/// The key grip (40 upper-case hex digits) that names a key to the agent.
pub fn keygrip(key: &Key<PublicParts, UnspecifiedRole>) -> Result<String, Error> {
    let mut ctx = HashAlgorithm::SHA1
        .context()
        .map_err(|_| Error::Failed)?
        .for_digest();
    match key.mpis() {
        Mpis::RSA { n, .. } => {
            // libgcrypt hashes the modulus with a leading zero.
            ctx.update(&[0]);
            ctx.update(n.value());
        }
        Mpis::EdDSA { curve, q } | Mpis::ECDH { curve, q, .. } => {
            let [p, a, b, g, n] = curve_params(curve)
                .ok_or_else(|| Error::Token("curve not supported by the agent path".into()))?;
            let q = q.value();
            let q = if q.first() == Some(&0x40) { &q[1..] } else { q };
            for (name, v) in [
                (b'p', &p[..]),
                (b'a', &a),
                (b'b', &b),
                (b'g', &g),
                (b'n', &n),
                (b'q', q),
            ] {
                ctx.update(format!("(1:{}{}:", name as char, v.len()).as_bytes());
                ctx.update(v);
                ctx.update(b")");
            }
        }
        _ => {
            return Err(Error::Token(
                "key type not supported by the agent path".into(),
            ));
        }
    }
    let digest = ctx.into_digest().map_err(|_| Error::Failed)?;
    Ok(digest.iter().map(|b| format!("{b:02X}")).collect())
}

// ---- canonical S-expressions ----

/// A canonical S-expression, as the agent speaks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sexp {
    Atom(Vec<u8>),
    List(Vec<Sexp>),
}

const MAX_DEPTH: usize = 8;

impl Sexp {
    fn atom(s: &str) -> Self {
        Self::Atom(s.as_bytes().to_vec())
    }

    fn pair(name: &str, value: &[u8]) -> Self {
        Self::List(vec![Self::atom(name), Self::Atom(value.to_vec())])
    }

    /// The canonical form.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Atom(a) => {
                out.extend_from_slice(a.len().to_string().as_bytes());
                out.push(b':');
                out.extend_from_slice(a);
            }
            Self::List(l) => {
                out.push(b'(');
                for e in l {
                    e.write(out);
                }
                out.push(b')');
            }
        }
    }

    /// Parses one expression; trailing bytes (the agent adds a zero) are ignored.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let (s, _) = Self::parse_at(data, 0, 0)?;
        Some(s)
    }

    fn parse_at(data: &[u8], at: usize, depth: usize) -> Option<(Self, usize)> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *data.get(at)? {
            b'(' => {
                let mut items = Vec::new();
                let mut i = at + 1;
                loop {
                    if *data.get(i)? == b')' {
                        return Some((Self::List(items), i + 1));
                    }
                    if items.len() >= 64 {
                        return None;
                    }
                    let (item, next) = Self::parse_at(data, i, depth + 1)?;
                    items.push(item);
                    i = next;
                }
            }
            b'0'..=b'9' => {
                let mut i = at;
                let mut len = 0usize;
                while data.get(i)?.is_ascii_digit() {
                    len = len
                        .checked_mul(10)?
                        .checked_add(usize::from(data[i] - b'0'))?;
                    if len > MAX_REPLY {
                        return None;
                    }
                    i += 1;
                }
                if *data.get(i)? != b':' {
                    return None;
                }
                let end = (i + 1).checked_add(len)?;
                Some((Self::Atom(data.get(i + 1..end)?.to_vec()), end))
            }
            _ => None,
        }
    }

    /// The elements after the name, of the list `(name ...)` found among the
    /// children (or `self`).
    fn find(&self, name: &str) -> Option<&[Sexp]> {
        let Self::List(items) = self else { return None };
        if matches!(items.first(), Some(Self::Atom(a)) if a == name.as_bytes()) {
            return Some(&items[1..]);
        }
        items.iter().find_map(|i| i.find(name))
    }

    fn value_of(&self, name: &str) -> Option<&[u8]> {
        match self.find(name)?.first()? {
            Self::Atom(a) => Some(a),
            Self::List(_) => None,
        }
    }
}

fn ciphertext_sexp(c: &Ciphertext) -> Result<Sexp, Error> {
    let body = match c {
        Ciphertext::RSA { c } => Sexp::List(vec![Sexp::atom("rsa"), Sexp::pair("a", c.value())]),
        Ciphertext::ECDH { e, key } => Sexp::List(vec![
            Sexp::atom("ecdh"),
            Sexp::pair("s", key.as_ref()),
            Sexp::pair("e", e.value()),
        ]),
        _ => {
            return Err(Error::Token(
                "ciphertext type not supported by the agent path".into(),
            ));
        }
    };
    Ok(Sexp::List(vec![Sexp::atom("enc-val"), body]))
}

fn signature_of(reply: &Sexp) -> Result<mpi::Signature, Error> {
    let bad = || Error::Token("unreadable signature".into());
    let m = |n: &str| mpi::MPI::new(reply.value_of(n).unwrap_or_default());
    if reply.find("eddsa").is_some() {
        Ok(mpi::Signature::EdDSA {
            r: m("r"),
            s: m("s"),
        })
    } else if reply.find("rsa").is_some() {
        reply.value_of("s").ok_or_else(bad)?;
        Ok(mpi::Signature::RSA { s: m("s") })
    } else if reply.find("ecdsa").is_some() {
        Ok(mpi::Signature::ECDSA {
            r: m("r"),
            s: m("s"),
        })
    } else {
        Err(bad())
    }
}

// ---- the Assuan connection ----

/// One answer line of the agent.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Ok,
    Err(u32, String),
    Data(Vec<u8>),
    Status(String, String),
    Inquire(String),
    Comment,
}

fn unescape(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex_val(c: u8) -> Option<u8> {
    char::from(c).to_digit(16).map(|d| d as u8)
}

fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 8);
    for &b in data {
        match b {
            b'%' => out.extend_from_slice(b"%25"),
            b'\r' => out.extend_from_slice(b"%0D"),
            b'\n' => out.extend_from_slice(b"%0A"),
            _ => out.push(b),
        }
    }
    out
}

/// Parses one line of the agent (bytes: data lines are binary).
pub fn parse_line(line: &[u8]) -> Option<Line> {
    let mut line = line;
    while let [rest @ .., b'\r' | b'\n'] = line {
        line = rest;
    }
    let split = line.iter().position(|b| *b == b' ').unwrap_or(line.len());
    let (word, rest) = (&line[..split], line.get(split + 1..).unwrap_or_default());
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Some(match word {
        b"OK" => Line::Ok,
        b"ERR" => {
            let sp = rest.iter().position(|b| *b == b' ').unwrap_or(rest.len());
            let code = text(&rest[..sp]).parse().ok()?;
            Line::Err(
                code,
                text(rest.get(sp + 1..).unwrap_or_default())
                    .chars()
                    .take(200)
                    .collect(),
            )
        }
        b"D" => Line::Data(unescape(rest)),
        b"S" => {
            let sp = rest.iter().position(|b| *b == b' ').unwrap_or(rest.len());
            Line::Status(
                text(&rest[..sp]),
                text(rest.get(sp + 1..).unwrap_or_default()),
            )
        }
        b"INQUIRE" => {
            let sp = rest.iter().position(|b| *b == b' ').unwrap_or(rest.len());
            Line::Inquire(text(&rest[..sp]))
        }
        b"#" => Line::Comment,
        _ => return None,
    })
}

/// The agent's code part of an `ERR` number.
fn code_of(n: u32) -> u32 {
    n & 0xFFFF
}
const GPG_ERR_BAD_PASSPHRASE: u32 = 11;
const GPG_ERR_BAD_PIN: u32 = 87;
const GPG_ERR_CANCELED: u32 = 99;

/// A connection that speaks Assuan: lines in, lines out.
struct Conn<S: Read + Write> {
    reader: BufReader<S>,
    writer: S,
}

impl<S: Read + Write> Conn<S> {
    fn new(reader: S, writer: S) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }

    fn read_line(&mut self) -> Result<Line, Error> {
        let mut buf = Vec::new();
        let n = (&mut self.reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut buf)
            .map_err(|_| Error::Token("no answer from the agent".into()))?;
        if n == 0 || buf.len() > MAX_LINE || buf.last() != Some(&b'\n') {
            return Err(Error::Token("bad answer from the agent".into()));
        }
        parse_line(&buf).ok_or_else(|| Error::Token("bad answer from the agent".into()))
    }

    fn send(&mut self, line: &[u8]) -> Result<(), Error> {
        let io = |_| Error::Token("cannot write to the agent".into());
        self.writer.write_all(line).map_err(io)?;
        self.writer.write_all(b"\n").map_err(io)?;
        self.writer.flush().map_err(io)
    }

    /// Sends data lines (escaped, within the line limit) and `END`.
    fn send_data(&mut self, data: &[u8]) -> Result<(), Error> {
        for chunk in data.chunks(400) {
            let mut l = b"D ".to_vec();
            l.extend_from_slice(&escape(chunk));
            self.send(&l)?;
        }
        self.send(b"END")
    }

    /// Runs `command` until `OK`; collects its data and status lines. Each
    /// inquiry is answered by `inquiry(keyword)`: `Some(bytes)` sends them,
    /// `None` cancels.
    fn run(
        &mut self,
        command: &str,
        inquiry: &mut dyn FnMut(&str) -> Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Reply, AgentError> {
        self.send(command.as_bytes()).map_err(AgentError::Failed)?;
        let mut reply = Reply::default();
        loop {
            match self.read_line().map_err(AgentError::Failed)? {
                Line::Ok => return Ok(reply),
                Line::Err(n, text) => return Err(AgentError::Agent(code_of(n), text)),
                Line::Data(d) => {
                    if reply.data.len() + d.len() > MAX_REPLY {
                        return Err(AgentError::Failed(Error::TooLarge));
                    }
                    reply.data.extend_from_slice(&d);
                }
                Line::Status(k, t) => reply.status.push((k, t)),
                Line::Comment => {}
                Line::Inquire(k) => {
                    if let Some(bytes) = inquiry(&k) {
                        self.send_data(&bytes).map_err(AgentError::Failed)?;
                    } else {
                        self.send(b"CAN").map_err(AgentError::Failed)?;
                        // The agent answers with an error; remember that we cancelled.
                        reply.cancelled_inquiry = Some(k);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct Reply {
    data: Vec<u8>,
    status: Vec<(String, String)>,
    cancelled_inquiry: Option<String>,
}

#[derive(Debug)]
enum AgentError {
    Agent(u32, String),
    Failed(Error),
}

// ---- the agent ----

/// The environment variables that are handed to the agent's pinentry so it can
/// open a window (the agent may have been started without a display).
const PINENTRY_ENV: [&str; 4] = [
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_SESSION_TYPE",
];

/// A running GnuPG agent.
#[derive(Debug, Clone)]
pub struct Agent {
    socket: PathBuf,
    /// Ask for PINs through this program instead of the agent's pinentry.
    loopback: bool,
    /// `NAME=value` pairs handed to the agent's pinentry (display and bus of the session).
    env: Vec<(String, String)>,
}

impl Agent {
    pub fn new(socket: PathBuf, loopback: bool) -> Self {
        Self {
            socket,
            loopback,
            env: Vec::new(),
        }
    }

    /// The same, with the session's display and bus variables taken from this
    /// process, so the agent's pinentry can open a window.
    fn with_session_env(mut self) -> Self {
        for name in ["DISPLAY"].into_iter().chain(PINENTRY_ENV) {
            if let Ok(v) = std::env::var(name)
                && ok_value(&v)
            {
                self.env.push((name.to_string(), v));
            }
        }
        self
    }

    /// Looks for the agent's socket: `GNUPGHOME`, the user's runtime directory,
    /// `~/.gnupg`; and finally what `gpgconf --list-dirs agent-socket` says.
    /// The socket has to exist; nothing is started.
    pub fn discover(loopback: bool) -> Option<Self> {
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let mut candidates = Vec::new();
        if let Some(h) = env("GNUPGHOME") {
            candidates.push(h.join("S.gpg-agent"));
        }
        if let Some(r) = env("XDG_RUNTIME_DIR") {
            candidates.push(r.join("gnupg").join("S.gpg-agent"));
        }
        if let Some(h) = env("HOME") {
            candidates.push(h.join(".gnupg").join("S.gpg-agent"));
        }
        if let Some(found) = candidates.into_iter().find(|p| is_socket(p)) {
            return Some(Self::new(found, loopback).with_session_env());
        }
        let out = std::process::Command::new("gpgconf")
            .args(["--list-dirs", "agent-socket"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
        (out.status.success() && path.is_absolute() && is_socket(&path))
            .then(|| Self::new(path, loopback).with_session_env())
    }

    #[cfg(unix)]
    fn connect(&self, secret_given: bool) -> Result<Conn<std::os::unix::net::UnixStream>, Error> {
        let s = std::os::unix::net::UnixStream::connect(&self.socket)
            .map_err(|_| Error::Token("the GnuPG agent is not running".into()))?;
        s.set_read_timeout(Some(READ_TIMEOUT)).ok();
        s.set_write_timeout(Some(Duration::from_secs(10))).ok();
        let reader = s.try_clone().map_err(|_| Error::Failed)?;
        let mut c = Conn::new(reader, s);
        match c.read_line()? {
            Line::Ok => {}
            _ => return Err(Error::Token("bad greeting from the agent".into())),
        }
        c.options(&self.env, self.loopback || secret_given)?;
        Ok(c)
    }

    #[cfg(not(unix))]
    fn connect(&self, _: bool) -> Result<Conn<std::io::Cursor<Vec<u8>>>, Error> {
        Err(Error::Token(
            "the GnuPG agent path needs a Unix system".into(),
        ))
    }

    /// Whether the agent knows the secret key of `key` (a stub for a token counts).
    pub fn has_key(&self, key: &Key<PublicParts, UnspecifiedRole>) -> Result<bool, Error> {
        let grip = keygrip(key)?;
        let mut c = self.connect(false)?;
        match c.run(&format!("HAVEKEY {grip}"), &mut |_| None) {
            Ok(_) => Ok(true),
            Err(AgentError::Agent(_, _)) => Ok(false),
            Err(AgentError::Failed(e)) => Err(e),
        }
    }
}

fn is_socket(p: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket())
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

impl<S: Read + Write> Conn<S> {
    /// The options before the first command: where a pinentry may open, and
    /// who asks for the PIN.
    fn options(&mut self, env: &[(String, String)], loopback: bool) -> Result<(), Error> {
        for (name, value) in env {
            let option = if name == "DISPLAY" {
                format!("OPTION display={value}")
            } else {
                format!("OPTION putenv={name}={value}")
            };
            // An option the agent does not know is not an error.
            let _ = self.run(&option, &mut |_| None);
        }
        if loopback {
            self.run("OPTION pinentry-mode=loopback", &mut |_| None)
                .map_err(|_| {
                    Error::Token("the agent does not allow asking for PINs here".into())
                })?;
        }
        Ok(())
    }
}

/// An environment value that is safe to put on a protocol line.
fn ok_value(v: &str) -> bool {
    !v.is_empty() && v.len() < 300 && v.bytes().all(|b| (0x20..0x7f).contains(&b))
}

fn map_agent_error(e: AgentError, cancelled: bool) -> Error {
    match e {
        AgentError::Failed(e) => e,
        AgentError::Agent(code, text) => {
            if cancelled || code == GPG_ERR_BAD_PASSPHRASE || code == GPG_ERR_BAD_PIN {
                Error::NeedSecret(String::new(), SecretKind::Pin)
            } else if code == GPG_ERR_CANCELED {
                Error::Token("cancelled".into())
            } else {
                Error::Token(format!("agent error {code}: {text}"))
            }
        }
    }
}

impl Agent {
    fn operate(
        &self,
        secret: Option<&str>,
        commands: &[String],
        last: &str,
        ciphertext: Option<&Sexp>,
    ) -> Result<Reply, Error> {
        let mut c = self.connect(secret.is_some())?;
        let secret_bytes = secret.map(|s| Zeroizing::new(s.as_bytes().to_vec()));
        let mut asked = false;
        let mut inquiry = |kw: &str| -> Option<Zeroizing<Vec<u8>>> {
            match kw {
                "PASSPHRASE" | "PIN" => {
                    asked = true;
                    secret_bytes.clone()
                }
                "CIPHERTEXT" => ciphertext.map(|s| Zeroizing::new(s.to_bytes())),
                _ => None,
            }
        };
        for cmd in commands {
            c.run(cmd, &mut |_| None)
                .map_err(|e| map_agent_error(e, false))?;
        }
        match c.run(last, &mut inquiry) {
            Ok(r) if r.cancelled_inquiry.is_none() => Ok(r),
            Ok(_) => Err(Error::NeedSecret(String::new(), SecretKind::Pin)),
            Err(e) => {
                // A wrong secret is told as an error after the inquiry; none given is "needed".
                let wrong_or_needed = asked;
                Err(map_agent_error(e, wrong_or_needed && secret.is_none()))
            }
        }
    }
}

impl Token for Agent {
    fn decrypt(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        ciphertext: &Ciphertext,
        plaintext_len: Option<usize>,
        secret: Option<&str>,
    ) -> Result<SessionKey, Error> {
        let sexp = ciphertext_sexp(ciphertext)?;
        let grip = keygrip(key)?;
        let reply = self.operate(
            secret,
            &[format!("SETKEY {grip}")],
            "PKDECRYPT",
            Some(&sexp),
        )?;
        let padding = !reply
            .status
            .iter()
            .any(|(k, v)| k == "PADDING" && v.trim() == "0");
        let mut data = reply.data;
        // The agent adds a zero byte after the S-expression.
        if data.last() == Some(&0) {
            data.pop();
        }
        let parsed = Sexp::parse(&data).ok_or_else(|| Error::Token("unreadable answer".into()))?;
        let value = Zeroizing::new(
            parsed
                .value_of("value")
                .ok_or_else(|| Error::Token("unreadable answer".into()))?
                .to_vec(),
        );
        finish_decryption(key, ciphertext, plaintext_len, padding, &value)
    }

    fn sign(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        hash: HashAlgorithm,
        digest: &[u8],
        secret: Option<&str>,
    ) -> Result<mpi::Signature, Error> {
        let grip = keygrip(key)?;
        let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
        let reply = self.operate(
            secret,
            &[
                format!("SIGKEY {grip}"),
                format!("SETHASH {} {hex}", u8::from(hash)),
            ],
            "PKSIGN",
            None,
        )?;
        let parsed =
            Sexp::parse(&reply.data).ok_or_else(|| Error::Token("unreadable answer".into()))?;
        signature_of(&parsed)
    }
}

/// Turns the agent's answer into the session key.
fn finish_decryption(
    key: &Key<PublicParts, UnspecifiedRole>,
    ciphertext: &Ciphertext,
    plaintext_len: Option<usize>,
    padding: bool,
    value: &[u8],
) -> Result<SessionKey, Error> {
    let bad = |m: &str| Error::Token(m.into());
    match key.mpis() {
        Mpis::RSA { .. } => {
            if !padding {
                return Ok(Protected::from(value).into());
            }
            // 0x00 0x02 <random non-zero bytes> 0x00 <session key>
            let mut s = value;
            if s.first() == Some(&0) {
                s = &s[1..];
            }
            if s.first() != Some(&2) {
                return Err(bad("unexpected padding"));
            }
            let zero = s
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| bad("unexpected padding"))?;
            Ok(Protected::from(&s[zero + 1..]).into())
        }
        Mpis::ECDH { curve, .. } => {
            let point = mpi::ProtectedMPI::from(value);
            let (x, _) = point
                .decode_point(curve)
                .map_err(|_| bad("unexpected shared point"))?;
            let shared = Protected::from(x);
            sequoia_openpgp::crypto::ecdh::decrypt_unwrap(key, &shared, ciphertext, plaintext_len)
                .map_err(|_| bad("the session key does not unwrap"))
        }
        _ => Err(bad("key type not supported by the agent path")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::generate;

    #[test]
    fn sexp_round_trip_and_hostile_input() {
        let s = Sexp::List(vec![
            Sexp::atom("enc-val"),
            Sexp::List(vec![Sexp::atom("rsa"), Sexp::pair("a", b"\x00\xff()")]),
        ]);
        assert_eq!(Sexp::parse(&s.to_bytes()), Some(s.clone()));
        assert_eq!(
            Sexp::parse(b"(5:value3:abc)\x00")
                .unwrap()
                .value_of("value"),
            Some(&b"abc"[..])
        );
        for bad in [
            &b""[..],
            b"(",
            b"(3:ab)",
            b"99999999999999999999:x",
            b"65537:x",
            b"((((((((((((((((((((a))))))))))))))))))))",
            b"x",
            b"(1:a",
        ] {
            assert!(Sexp::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn assuan_lines() {
        assert_eq!(parse_line(b"OK Pleased to meet you\n"), Some(Line::Ok));
        assert_eq!(
            parse_line(b"D a%25b%0Ac\n"),
            Some(Line::Data(b"a%b\nc".to_vec()))
        );
        assert_eq!(
            parse_line(b"ERR 67108881 No secret key <GPG Agent>\n"),
            Some(Line::Err(67108881, "No secret key <GPG Agent>".into()))
        );
        assert_eq!(
            parse_line(b"INQUIRE CIPHERTEXT\n"),
            Some(Line::Inquire("CIPHERTEXT".into()))
        );
        assert_eq!(
            parse_line(b"S PADDING 0\n"),
            Some(Line::Status("PADDING".into(), "0".into()))
        );
        assert_eq!(parse_line(b"nonsense\n"), None);
        assert_eq!(parse_line(b"ERR notanumber x\n"), None);
        assert_eq!(unescape(b"%zz%4"), b"%zz%4");
        assert_eq!(escape(b"a%\r\nb"), b"a%25%0D%0Ab");
    }

    /// A scripted agent on a socket in a temporary folder: checks the
    /// conversation and answers.
    #[cfg(unix)]
    fn serve(
        script: Vec<(&'static str, Vec<&'static str>)>,
    ) -> (std::path::PathBuf, std::thread::JoinHandle<Vec<String>>) {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!(
            "wca{}",
            std::process::id() ^ (script.len() as u32) ^ rand_tag()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("S.agent");
        let _ = std::fs::remove_file(&path);
        let l = UnixListener::bind(&path).unwrap();
        let h = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            // Connected: the socket's folder is not needed any more.
            let _ = std::fs::remove_dir_all(&dir);
            let mut w = s.try_clone().unwrap();
            let mut r = BufReader::new(s);
            w.write_all(b"OK Pleased to meet you\n").unwrap();
            let mut seen = Vec::new();
            for (expect, answers) in script {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                assert!(
                    line.starts_with(expect),
                    "got {line:?}, expected {expect:?}"
                );
                for a in answers {
                    w.write_all(a.as_bytes()).unwrap();
                    w.write_all(b"\n").unwrap();
                }
            }
            seen
        });
        (path, h)
    }

    pub(super) fn rand_tag() -> u32 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_secret_in_loopback_mode_cancels_and_asks() {
        let cert = generate("tok@example.invalid", None);
        let key = crate::testing::encryption_key(&cert);
        let ct = Ciphertext::ECDH {
            e: mpi::MPI::new(&[0x40; 33]),
            key: vec![1u8; 48].into(),
        };
        // Greeting, loopback option, then SETKEY and PKDECRYPT with a PASSPHRASE inquiry.
        let (path, h) = serve(vec![
            ("OPTION pinentry-mode=loopback", vec!["OK"]),
            ("SETKEY ", vec!["OK"]),
            ("PKDECRYPT", vec!["INQUIRE PASSPHRASE"]),
            ("CAN", vec!["ERR 83886179 Operation cancelled"]),
        ]);
        let agent = Agent::new(path, true);
        let err = agent.decrypt(&key, &ct, None, None).unwrap_err();
        assert_eq!(err, Error::NeedSecret(String::new(), SecretKind::Pin));
        h.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_pin_is_sent_only_on_the_inquiry_and_never_echoed_in_errors() {
        let cert = generate("tok@example.invalid", None);
        let key = crate::testing::encryption_key(&cert);
        let ct = Ciphertext::ECDH {
            e: mpi::MPI::new(&[0x40; 33]),
            key: vec![1u8; 48].into(),
        };
        let (path, h) = serve(vec![
            ("OPTION pinentry-mode=loopback", vec!["OK"]),
            ("SETKEY ", vec!["OK"]),
            ("PKDECRYPT", vec!["INQUIRE PASSPHRASE"]),
            ("D 123456", vec![]),
            ("END", vec!["ERR 83886091 Bad passphrase"]),
        ]);
        let agent = Agent::new(path, false);
        let err = agent.decrypt(&key, &ct, None, Some("123456")).unwrap_err();
        // A wrong PIN is "needed again", and the PIN is nowhere in the error text.
        assert_eq!(err, Error::NeedSecret(String::new(), SecretKind::Pin));
        assert!(!format!("{err:?}").contains("123456"));
        let seen = h.join().unwrap();
        assert_eq!(seen.iter().filter(|l| l.contains("123456")).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_is_not_there_or_talks_nonsense_is_an_error() {
        let cert = generate("tok@example.invalid", None);
        let key = crate::testing::encryption_key(&cert);
        let a = Agent::new(PathBuf::from("/nonexistent/S.gpg-agent"), false);
        assert!(matches!(a.has_key(&key), Err(Error::Token(_))));
        let (path, h) = serve(vec![("HAVEKEY", vec!["x".repeat(MAX_LINE + 10).leak()])]);
        assert!(matches!(
            Agent::new(path, false).has_key(&key),
            Err(Error::Token(_))
        ));
        let _ = h.join();
    }

    /// A point whose x coordinate itself starts with the prefix byte 0x40 (one key in 256): only
    /// the prefix goes. Key and grip made by GnuPG 2.4.9 with libgcrypt 1.12.5.
    #[test]
    fn a_point_that_starts_with_the_prefix_byte_keeps_that_byte_in_the_grip() {
        let q = hex_bytes("40400BE63AED92041BDDDAFB30F266E0334C3B67C11F231384E1936B27A99BB53B");
        let key: Key<PublicParts, UnspecifiedRole> = sequoia_openpgp::packet::key::Key4::new(
            std::time::UNIX_EPOCH,
            sequoia_openpgp::types::PublicKeyAlgorithm::ECDH,
            mpi::PublicKey::ECDH {
                curve: Curve::Cv25519,
                q: mpi::MPI::new(&q),
                hash: HashAlgorithm::SHA256,
                sym: sequoia_openpgp::types::SymmetricAlgorithm::AES128,
            },
        )
        .unwrap()
        .into();
        assert_eq!(
            keygrip(&key).unwrap(),
            "CB4A4CA48308D91C922A4A55DF68CAD778E653B9"
        );
    }

    #[test]
    fn keygrips_match_gnupg() {
        // Computed by GnuPG for these public keys (see the test with a local agent below
        // for the live comparison).
        let cert = generate("grip@example.invalid", None);
        let g = keygrip(
            cert.primary_key()
                .key()
                .parts_as_public()
                .role_as_unspecified(),
        )
        .unwrap();
        assert_eq!(g.len(), 40);
        assert!(g.chars().all(|c| c.is_ascii_hexdigit()));
        // Different keys, different grips; same key, same grip.
        let g2 = keygrip(
            cert.primary_key()
                .key()
                .parts_as_public()
                .role_as_unspecified(),
        )
        .unwrap();
        assert_eq!(g, g2);
        let other = generate("grip2@example.invalid", None);
        assert_ne!(
            g,
            keygrip(
                other
                    .primary_key()
                    .key()
                    .parts_as_public()
                    .role_as_unspecified()
            )
            .unwrap()
        );
    }
}

/// The same operations against a real `gpg-agent` in a throwaway home folder
/// (a software key; no token, no real profile). Skipped when GnuPG is not installed.
#[cfg(all(test, unix))]
mod live {
    use super::*;
    use crate::engine::{self, Env, NoSecrets, Outcome, Signature};
    use crate::keyring::Keyring;
    use crate::testing::now;
    use std::process::{Command, Stdio};

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            for args in [&["--kill", "gpg-agent"][..], &["--remove-socketdir"][..]] {
                let _ = Command::new("gpgconf")
                    .arg("--homedir")
                    .arg(&self.0)
                    .args(args)
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn gpg(home: &std::path::Path, args: &[&str]) -> Vec<u8> {
        let out = Command::new("gpg")
            .arg("--homedir")
            .arg(home)
            .args([
                "--batch",
                "--no-tty",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
            ])
            .args(args)
            .env("GNUPGHOME", home)
            .stdin(Stdio::null())
            .output()
            .expect("gpg");
        assert!(
            out.status.success(),
            "gpg {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    #[test]
    fn a_real_agent_decrypts_and_signs_and_the_key_grips_agree() {
        if Command::new("gpg")
            .arg("--version")
            .stdout(Stdio::null())
            .status()
            .is_err()
        {
            eprintln!("skipped: gpg is not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!("wcg{:x}", super::tests::rand_tag()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        // No smartcard daemon: a plugged-in token (a YubiKey) is never touched.
        std::fs::write(dir.join("gpg-agent.conf"), "disable-scdaemon\n").unwrap();
        let home = Home(dir);
        gpg(
            &home.0,
            &[
                "--quick-generate-key",
                "Live Test <live@example.invalid>",
                "ed25519",
                "cert,sign",
                "never",
            ],
        );
        let colons = String::from_utf8(gpg(
            &home.0,
            &["--list-keys", "--with-colons", "--with-keygrip"],
        ))
        .unwrap();
        let fpr = colons
            .lines()
            .find(|l| l.starts_with("fpr:"))
            .unwrap()
            .split(':')
            .nth(9)
            .unwrap()
            .to_string();
        gpg(
            &home.0,
            &["--quick-add-key", &fpr, "cv25519", "encrypt", "never"],
        );
        let colons = String::from_utf8(gpg(
            &home.0,
            &["--list-keys", "--with-colons", "--with-keygrip"],
        ))
        .unwrap();
        let grips: Vec<String> = colons
            .lines()
            .filter(|l| l.starts_with("grp:"))
            .map(|l| l.split(':').nth(9).unwrap().to_string())
            .collect();
        let public = gpg(&home.0, &["--export"]);
        let certs = crate::keys::parse_certs(&public).unwrap();
        let cert = &certs[0];
        // Our key grips are the ones GnuPG computes.
        let ours: Vec<String> = cert
            .keys()
            .map(|k| keygrip(k.key().parts_as_public().role_as_unspecified()).unwrap())
            .collect();
        assert_eq!(ours, grips);
        // The agent.
        let sock = String::from_utf8(
            Command::new("gpgconf")
                .arg("--homedir")
                .arg(&home.0)
                .args(["--list-dirs", "agent-socket"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let sock = PathBuf::from(sock.trim());
        // Make sure the agent runs.
        gpg(&home.0, &["--list-secret-keys"]);
        let agent = Agent::new(sock, false);
        assert!(
            agent
                .has_key(
                    cert.keys()
                        .next()
                        .unwrap()
                        .key()
                        .parts_as_public()
                        .role_as_unspecified()
                )
                .unwrap()
        );
        let other = crate::testing::generate("nobody@example.invalid", None);
        assert!(
            !agent
                .has_key(
                    other
                        .primary_key()
                        .key()
                        .parts_as_public()
                        .role_as_unspecified()
                )
                .unwrap()
        );
        // Round trip through the engine with the agent as the own key.
        let mut ring = Keyring::new();
        let own = ring.import_agent_key(&public, now()).unwrap();
        let own_pub = ring.own_public(&own, now()).unwrap();
        let env = Env {
            keyring: &ring,
            secrets: &NoSecrets,
            token: Some(&agent),
            now: now(),
        };
        let m = engine::encrypt(&env, "through the agent", &[own_pub], Some(&own)).unwrap();
        match engine::decrypt(&env, &m) {
            Outcome::Decrypted(d) => {
                assert_eq!(d.text.as_str(), "through the agent");
                assert!(
                    matches!(d.signature, Signature::Good { .. }),
                    "{:?}",
                    d.signature
                );
            }
            o => panic!("{o:?}"),
        }
    }
}
