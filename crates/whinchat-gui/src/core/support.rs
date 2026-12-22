//! The support bundle: what a person can send to a helper without sending
//! any content.
//!
//! Built locally, written to a folder the person chooses, never uploaded. It
//! holds only what an allowlist names: versions, the sandbox state of the
//! system, a few settings, the policy summary, the state of the processes
//! and the tails of their logs after redaction. No messages, no names of
//! accounts or contacts, no tokens, no keys; server names only when the
//! person asked for them. `MANIFEST.txt` lists every file with its size so
//! the person can look before sending.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use whinchat_redact::{Level, mask_hosts, redact};

/// The settings keys that go into the bundle (an allowlist: a new setting is
/// not in the bundle until it is named here).
const SETTING_KEYS: &[&str] = &[
    "language",
    "theme",
    "requireQuantumSafe",
    "loadExternalOnClick",
    "notificationHideContent",
    "fontScale",
    "compact",
    "showAbbr",
    "formatBar",
    "split",
    "splitRatio",
    "sendMode",
    "reducedMotion",
];

/// Lines of one log in the bundle, and bytes of one line.
const LOG_LINES: usize = 200;
const LOG_LINE_BYTES: usize = 400;

/// One account's process, without its name.
#[derive(Clone, Debug, Default)]
pub struct ProcessFacts {
    pub backend: String,
    pub state: String,
    pub sandbox: String,
    /// The server's host name (only used when the person asked for host names).
    pub server_host: String,
    pub log: Vec<String>,
}

/// What the bundle is made from. The hub collects it; nothing else is read.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub version: String,
    pub qt: String,
    pub kernel: String,
    pub landlock_abi: u32,
    pub seccomp: bool,
    pub flatpak: bool,
    pub session: String,
    /// The settings as the file holds them (every key; the allowlist picks).
    pub settings: Value,
    pub policy_summary: String,
    /// Feature name and whether it is on.
    pub features: Vec<(String, bool)>,
    pub processes: Vec<ProcessFacts>,
    /// Requests per feature and category, last 24 hours: (feature, category, count, host).
    pub traffic: Vec<(String, String, u64, String)>,
    pub include_hosts: bool,
}

/// The Qt version of the loaded library (`libQt6Core.so.6.x.y` in the memory
/// map), `unknown` when it cannot be told.
#[must_use]
pub fn qt_version() -> String {
    std::fs::read_to_string("/proc/self/maps")
        .ok()
        .and_then(|maps| {
            maps.lines().find_map(|l| {
                let name = l.rsplit('/').next()?;
                let v = name.strip_prefix("libQt6Core.so.")?;
                v.chars()
                    .all(|c| c.is_ascii_digit() || c == '.')
                    .then(|| v.to_string())
            })
        })
        .unwrap_or_else(|| "unknown".into())
}

fn kernel() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map_or_default(|s| s.trim().chars().take(80).collect())
}

impl Facts {
    /// The facts of this system (the parts that do not come from the core).
    #[must_use]
    pub fn of_system(version: &str) -> Self {
        Self {
            version: version.to_string(),
            qt: qt_version(),
            kernel: kernel(),
            landlock_abi: whinchat_sandbox::landlock_abi(),
            seccomp: whinchat_sandbox::seccomp_available(),
            flatpak: Path::new("/.flatpak-info").exists(),
            session: std::env::var("XDG_SESSION_TYPE")
                .unwrap_or_default()
                .chars()
                .take(20)
                .collect(),
            ..Self::default()
        }
    }
}

fn clean_line(line: &str, hosts: bool) -> String {
    // Redact the whole line (up to a bound that keeps the work small), then cut: a secret is
    // never cut in the middle and left half visible.
    let line: String = line.chars().take(LOG_LINE_BYTES * 4).collect();
    let out = redact(&line, Level::Personal);
    let out = mask_spoken_secrets(&out);
    let out = if hosts { out } else { mask_hosts(&out) };
    out.chars().take(LOG_LINE_BYTES).collect()
}

/// Words that name a credential; the word after one (`password hunter2`) is hidden in
/// a bundle, even where no key or header shape tells the redactor. More than the
/// live logs do: a helper does not need the sentence, and a wrongly hidden word costs
/// nothing.
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "pin",
    "secret",
    "token",
];
/// Words that follow those without being the value (`password is wrong`).
const NOT_A_VALUE: &[&str] = &[
    "is",
    "was",
    "for",
    "of",
    "and",
    "or",
    "the",
    "to",
    "not",
    "too",
    "has",
    "must",
    "should",
    "incorrect",
    "wrong",
    "invalid",
    "expired",
    "required",
    "missing",
    "empty",
    "changed",
    "mismatch",
    "check",
    "prompt",
    "dialog",
    "field",
    "store",
    "stored",
    "length",
    "policy",
    "<redacted>",
    "<token>",
    "<hidden>",
    "<email>",
];

fn mask_spoken_secrets(line: &str) -> String {
    let mut words: Vec<String> = line.split(' ').map(str::to_string).collect();
    for i in 0..words.len().saturating_sub(1) {
        let name = words[i]
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if !SECRET_WORDS.contains(&name.as_str()) {
            continue;
        }
        let next = &words[i + 1];
        let bare = next
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '<' && c != '>')
            .to_ascii_lowercase();
        if !bare.is_empty() && !NOT_A_VALUE.contains(&bare.as_str()) {
            words[i + 1] = "<redacted>".into();
        }
    }
    words.join(" ")
}

/// The files of the bundle, in order, with `MANIFEST.txt` last.
#[must_use]
pub fn build(f: &Facts) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add = |name: &str, text: String| files.push((name.to_string(), text.into_bytes()));

    add(
        "versions.txt",
        format!(
            "whinchat {}\nbackend host, plugin host, decoder: same release\nQt {}\n",
            f.version, f.qt
        ),
    );
    add(
        "system.txt",
        format!(
            "kernel {}\nlandlock abi {}\nseccomp {}\nflatpak {}\nsession {}\n",
            f.kernel,
            f.landlock_abi,
            if f.seccomp {
                "available"
            } else {
                "not available"
            },
            f.flatpak,
            f.session
        ),
    );
    let kept: serde_json::Map<String, Value> = f.settings.as_object().map_or_default(|o| {
        o.iter()
            .filter(|(k, _)| SETTING_KEYS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    });
    add(
        "settings.json",
        serde_json::to_string_pretty(&Value::Object(kept)).unwrap_or_default() + "\n",
    );
    add("policy.txt", format!("{}\n", f.policy_summary));
    let features: String = f
        .features
        .iter()
        .map(|(n, on)| format!("{n}: {}\n", if *on { "on" } else { "off" }))
        .collect();
    add("features.txt", features);

    let mut by_backend: BTreeMap<&str, u32> = BTreeMap::new();
    let mut text = String::new();
    for p in &f.processes {
        let n = by_backend.entry(p.backend.as_str()).or_insert(0);
        *n += 1;
        text.push_str(&format!(
            "{}-{n}: process {}, sandbox {}",
            p.backend, p.state, p.sandbox
        ));
        if f.include_hosts && !p.server_host.is_empty() {
            text.push_str(&format!(", server {}", p.server_host));
        }
        text.push('\n');
    }
    add("processes.txt", text);

    let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
    let mut logs: Vec<(String, String)> = Vec::new();
    for p in &f.processes {
        let n = seen.entry(p.backend.as_str()).or_insert(0);
        *n += 1;
        let start = p.log.len().saturating_sub(LOG_LINES);
        let body: String = p.log[start..]
            .iter()
            .map(|l| clean_line(l, f.include_hosts) + "\n")
            .collect();
        logs.push((format!("logs/{}-{n}.txt", p.backend), body));
    }
    for (name, body) in logs {
        add(&name, body);
    }
    let mut traffic = String::new();
    for (feature, category, count, host) in &f.traffic {
        traffic.push_str(&format!("{feature} / {category}: {count} requests"));
        if f.include_hosts && !host.is_empty() {
            traffic.push_str(&format!(" ({host})"));
        }
        traffic.push('\n');
    }
    add("traffic.txt", traffic);

    let mut manifest = String::from(
        "Whinchat support bundle\n\nThis bundle was made on your computer and was not sent anywhere.\nIt holds no messages and no tokens, keys or passwords.\n",
    );
    manifest.push_str(if f.include_hosts {
        "Server host names are included, because you asked for them.\n"
    } else {
        "Server host names are not included.\n"
    });
    manifest.push_str("\nFiles:\n");
    for (name, body) in &files {
        manifest.push_str(&format!("  {name}  {} bytes\n", body.len()));
    }
    manifest.push_str("  MANIFEST.txt\n");
    files.push(("MANIFEST.txt".into(), manifest.into_bytes()));
    files
}

// ---- the archive: tar (ustar, regular files) inside gzip ----

fn tar_header(name: &str, size: usize, mtime: u64) -> std::io::Result<[u8; 512]> {
    if name.len() > 99 || !name.is_ascii() {
        return Err(std::io::Error::other("name too long"));
    }
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    let mut put = |at: usize, len: usize, v: u64| {
        let s = format!("{v:0width$o}\0", width = len - 1);
        h[at..at + len].copy_from_slice(s.as_bytes());
    };
    put(100, 8, 0o600);
    put(108, 8, 0);
    put(116, 8, 0);
    put(124, 12, size as u64);
    put(136, 12, mtime);
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    Ok(h)
}

/// The files as a `.tar.gz`.
///
/// # Errors
/// A name is too long (never the case for [`build`]).
pub fn archive(files: &[(String, Vec<u8>)], mtime: u64) -> std::io::Result<Vec<u8>> {
    let mut tar = Vec::new();
    for (name, body) in files {
        tar.extend_from_slice(&tar_header(name, body.len(), mtime)?);
        tar.extend_from_slice(body);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.extend_from_slice(&[0u8; 1024]);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar)?;
    gz.finish()
}

/// Writes the bundle into `dir` (a private file `whinchat-support-<time>.tar.gz`) and
/// returns its path. Never overwrites a file.
///
/// # Errors
/// The folder is not writable, or the file exists.
pub fn write_to(dir: &Path, f: &Facts, now_secs: u64) -> std::io::Result<PathBuf> {
    let bytes = archive(&build(f), now_secs)?;
    let path = dir.join(format!("whinchat-support-{now_secs}.tar.gz"));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&path)?.write_all(&bytes)?;
    Ok(path)
}

/// The folder a `file://` URL or a path names, for the folder chooser's answer.
#[must_use]
pub fn folder_of(text: &str) -> Option<PathBuf> {
    let t = text.strip_prefix("file://").unwrap_or(text);
    let p = PathBuf::from(t);
    (p.is_absolute() && p.is_dir()).then_some(p)
}

/// `{"state": "idle|done|failed", "name": "<file name>"}` for the page.
#[must_use]
pub fn view_json(state: &str, name: &str) -> String {
    json!({"state": state, "name": name}).to_string()
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    /// Reads a `.tar.gz` made by [`archive`]: (name, body).
    fn unpack(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut tar)
            .unwrap();
        let mut out = Vec::new();
        let mut at = 0;
        while at + 512 <= tar.len() && tar[at] != 0 {
            let h = &tar[at..at + 512];
            let name =
                String::from_utf8(h[..100].iter().copied().take_while(|b| *b != 0).collect())
                    .unwrap();
            let size_text = std::str::from_utf8(&h[124..135]).unwrap();
            let size = usize::from_str_radix(size_text.trim_matches('\0').trim(), 8).unwrap();
            // The checksum field must match.
            let mut copy = h.to_vec();
            copy[148..156].copy_from_slice(b"        ");
            let sum: u32 = copy.iter().map(|b| u32::from(*b)).sum();
            let stored = std::str::from_utf8(&h[148..154]).unwrap();
            assert_eq!(
                u32::from_str_radix(stored, 8).unwrap(),
                sum,
                "checksum of {name}"
            );
            out.push((name, tar[at + 512..at + 512 + size].to_vec()));
            at += 512 + size.div_ceil(512) * 512;
        }
        out
    }

    // Planted values: none may appear anywhere in the bundle. Written in pieces so that
    // secret scanners do not take the fixtures for leaks.
    const PASSWORD: &str = concat!("hunter2", "-planted");
    const TOKEN: &str = concat!("tok_planted_", "0123456789abcdefghijklmnop");
    const JWT: &str = concat!("eyJplantedheader", ".eyJplantedbody", ".plantedsig");

    const PLANTS: &[&str] = &[
        PASSWORD,
        "alice.planted@mail.example.invalid",
        "Planted Person",
        "chat.planted-corp.example.invalid",
        "198.51.100.77",
        TOKEN,
        "planted message text",
        JWT,
        "Area Planted",
    ];

    fn fixture(include_hosts: bool) -> Facts {
        Facts {
            version: "0.1.0-test".into(),
            qt: "6.9.0".into(),
            kernel: "6.12.1".into(),
            landlock_abi: 8,
            seccomp: true,
            flatpak: false,
            session: "wayland".into(),
            settings: json!({
                "language": "de", "theme": "dark", "requireQuantumSafe": true,
                "accent": "#112233",
                "notifications": {"areas": {"Area Planted": {"enabled": true}}},
                "secretNote": PASSWORD,
                "label": "Planted Person",
            }),
            policy_summary: "policy files: 1\nlocked: require_quantum_safe".into(),
            features: vec![("plugins".into(), false), ("update check".into(), true)],
            processes: vec![
                ProcessFacts {
                    backend: "talk".into(),
                    state: "running".into(),
                    sandbox: "active".into(),
                    server_host: "chat.planted-corp.example.invalid".into(),
                    log: vec![
                        "start ok".into(),
                        format!("login alice.planted@mail.example.invalid password {PASSWORD}"),
                        format!(r#"{{"access_token":"{TOKEN}","displayName":"Planted Person"}}"#),
                        "GET https://chat.planted-corp.example.invalid:8443/ocs from 198.51.100.77"
                            .into(),
                        format!("Authorization: Bearer {TOKEN}"),
                        format!("token {JWT}"),
                        r#"{"content":"planted message text","subject":"planted message text"}"#
                            .into(),
                        format!("proxy https://alice:{PASSWORD}@proxy.example.invalid:8443"),
                    ],
                },
                ProcessFacts {
                    backend: "matrix".into(),
                    state: "failed".into(),
                    sandbox: "files-only".into(),
                    ..ProcessFacts::default()
                },
            ],
            traffic: vec![(
                "messages".into(),
                "messages".into(),
                12,
                "chat.planted-corp.example.invalid".into(),
            )],
            include_hosts,
        }
    }

    fn all_bytes(files: &[(String, Vec<u8>)]) -> String {
        files
            .iter()
            .map(|(n, b)| format!("{n}\n{}", String::from_utf8_lossy(b)))
            .collect()
    }

    #[test]
    fn the_golden_bundle_holds_none_of_the_planted_values() {
        let facts = fixture(false);
        let files = build(&facts);
        // Also inside the compressed archive: unpack it and look again.
        let packed = archive(&files, 1_700_000_000).unwrap();
        for bytes in [all_bytes(&files), all_bytes(&unpack(&packed))] {
            for p in PLANTS {
                assert!(!bytes.contains(p), "{p} is in the bundle:\n{bytes}");
            }
        }
        // The raw archive does not contain them either (it is compressed, but a
        // stored block would show them).
        for p in PLANTS {
            assert!(!packed.windows(p.len()).any(|w| w == p.as_bytes()));
        }
        let names: Vec<_> = unpack(&packed).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names.last().map(String::as_str), Some("MANIFEST.txt"));
        assert!(names.contains(&"logs/talk-1.txt".to_string()));
        assert!(names.contains(&"processes.txt".to_string()));
    }

    #[test]
    fn what_helps_a_helper_is_in_it() {
        let files = build(&fixture(false));
        let get = |n: &str| {
            String::from_utf8(files.iter().find(|(f, _)| f == n).unwrap().1.clone()).unwrap()
        };
        assert!(
            get("versions.txt").contains("0.1.0-test") && get("versions.txt").contains("Qt 6.9.0")
        );
        assert!(get("system.txt").contains("landlock abi 8"));
        let settings: Value = serde_json::from_str(&get("settings.json")).unwrap();
        assert_eq!(settings["theme"], "dark");
        // Only allowlisted keys.
        assert!(settings.get("accent").is_none() && settings.get("notifications").is_none());
        assert!(settings.get("secretNote").is_none() && settings.get("label").is_none());
        assert!(get("processes.txt").contains("talk-1: process running, sandbox active"));
        assert!(get("processes.txt").contains("matrix-1: process failed"));
        assert!(get("logs/talk-1.txt").contains("start ok"));
        assert!(get("traffic.txt").contains("messages / messages: 12 requests"));
        let manifest = get("MANIFEST.txt");
        for (name, body) in &files {
            if name != "MANIFEST.txt" {
                assert!(
                    manifest.contains(&format!("{name}  {} bytes", body.len())),
                    "{name}"
                );
            }
        }
        assert!(manifest.contains("Server host names are not included"));
    }

    #[test]
    fn host_names_come_only_when_asked_for_and_the_rest_stays_out() {
        let files = build(&fixture(true));
        let all = all_bytes(&files);
        assert!(all.contains("chat.planted-corp.example.invalid"));
        for p in PLANTS
            .iter()
            .filter(|p| **p != "chat.planted-corp.example.invalid" && **p != "198.51.100.77")
        {
            assert!(!all.contains(p), "{p} is in the bundle");
        }
        assert!(all.contains("Server host names are included"));
    }

    #[test]
    fn a_long_log_is_cut_and_the_file_is_private() {
        let mut f = fixture(false);
        f.processes[0].log = (0..1000)
            .map(|i| format!("line {i} {}", "x".repeat(2000)))
            .collect();
        let files = build(&f);
        let log = &files
            .iter()
            .find(|(n, _)| n == "logs/talk-1.txt")
            .unwrap()
            .1;
        let text = String::from_utf8_lossy(log);
        assert_eq!(text.lines().count(), LOG_LINES);
        assert!(
            text.lines()
                .all(|l| l.chars().count() <= LOG_LINE_BYTES + 20)
        );
        let dir = crate::core::settings::temp_dir("support-write");
        let path = write_to(&dir, &f, 1_700_000_001).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(write_to(&dir, &f, 1_700_000_001).is_err(), "no overwrite");
        assert!(!unpack(&std::fs::read(path).unwrap()).is_empty());
    }

    #[test]
    fn folders_are_taken_from_urls_and_paths() {
        let d = crate::core::settings::temp_dir("support-folder");
        let p = d.to_str().unwrap();
        assert_eq!(folder_of(&format!("file://{p}")), Some(d.to_path_buf()));
        assert_eq!(folder_of(p), Some(d.to_path_buf()));
        assert_eq!(folder_of("relative/dir"), None);
        assert_eq!(folder_of("/nonexistent-folder-for-test"), None);
    }
}
