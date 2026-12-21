//! The report, and what the review shows of it.
//!
//! A [`Report`] holds only the data types listed in `docs/crash-reports.md`. [`Payload`] turns it
//! into the exact bytes that are shown in the review dialog and, after a click, posted:
//! a [`Selection`] of the optional parts, and the fields rendered with their real values.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::scrub;
use crate::time::utc_minute;

/// Bumped when a field is added, removed or changes meaning.
pub const SCHEMA: u32 = 1;
/// Bounds on what a report holds (a report is a few KiB; this keeps a bug from making it large).
pub const MAX_STACK_FRAMES: usize = 40;
pub const MAX_LOG_LINES: usize = 40;
pub const MAX_LINE_CHARS: usize = 240;
pub const MAX_REPORT_BYTES: usize = 64 * 1024;

/// What failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// A Rust panic (the place is recorded).
    Panic,
    /// A process was ended by a signal.
    Signal,
    /// A process ended with an exit code other than 0.
    Exit,
    /// A process did not answer in time and was killed.
    Timeout,
    /// The previous run of the program ended without a clean shutdown (a crash, a kill, a power
    /// loss or the end of the session: the program cannot tell which).
    Unclean,
}

impl EventKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Panic => "panic",
            Self::Signal => "signal",
            Self::Exit => "exit",
            Self::Timeout => "timeout",
            Self::Unclean => "unclean",
        }
    }
}

/// What the program knows when something fails; everything is checked and cleaned by
/// [`Recorder::record`](crate::Recorder::record) before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// `gui`, `host:<backend>`, `decoder`, `plugin-host`.
    pub component: String,
    pub kind: EventKind,
    /// The file and line of a panic as the compiler gave them.
    pub location: Option<String>,
    /// The text of a process's exit status (`signal: 31 (SIGSYS)`, `exit status: 3`).
    pub status: Option<String>,
    /// The text of a captured backtrace (`Backtrace`'s `Display`).
    pub backtrace: Option<String>,
}

impl Event {
    pub fn new(component: &str, kind: EventKind) -> Self {
        Self {
            component: component.to_string(),
            kind,
            location: None,
            status: None,
            backtrace: None,
        }
    }
}

/// What does not change during a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub version: String,
    /// Where the build came from (a short commit id), `unknown` without one.
    pub build_id: String,
    /// `debug` or `release`.
    pub build_profile: String,
    /// The Qt version of the run (`6.9.1`), or empty.
    pub qt_version: String,
}

/// What changes during a run: counts and states, and the host names the person may add.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    pub accounts: u32,
    pub accounts_connected: u32,
    /// `(backend id, phase)` of the backend processes, for example `("talk", "running")`.
    pub processes: Vec<(String, String)>,
    /// The sandbox of the failing component as a class: `active`, `files-only`, `calls-only`,
    /// `unsupported`, `off`, `developer`, or `unknown`.
    pub sandbox: String,
    /// Host names of the person's servers: only offered at review time.
    pub hosts: Vec<String>,
}

/// A stored report. No field can hold free text from outside: strings come from this program's
/// own constants or went through [`scrub`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub schema: u32,
    pub component: String,
    pub kind: Option<EventKind>,
    pub time_utc: String,
    pub version: String,
    pub build_id: String,
    pub build_profile: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub qt_version: String,
    pub sandbox: String,
    pub panic_location: String,
    pub signal: String,
    pub exit_code: Option<i32>,
    pub stack: Vec<String>,
    pub log_tail: Vec<String>,
    pub accounts: u32,
    pub accounts_connected: u32,
    pub processes: Vec<(String, String)>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            component: String::new(),
            kind: None,
            time_utc: String::new(),
            version: String::new(),
            build_id: String::new(),
            build_profile: String::new(),
            os: String::new(),
            kernel: String::new(),
            arch: String::new(),
            qt_version: String::new(),
            sandbox: String::new(),
            panic_location: String::new(),
            signal: String::new(),
            exit_code: None,
            stack: Vec::new(),
            log_tail: Vec::new(),
            accounts: 0,
            accounts_connected: 0,
            processes: Vec::new(),
        }
    }
}

/// `unknown` for an empty value.
fn or_unknown(s: &str) -> String {
    if s.is_empty() { "unknown" } else { s }.to_string()
}

impl Report {
    /// Builds the report of `event`. `log` are lines of the scrubbed log (oldest first).
    pub fn build(
        event: &Event,
        env: &Environment,
        ctx: &Context,
        host: &HostInfo,
        log: &[String],
        now_secs: i64,
    ) -> Self {
        let status = event.status.as_deref().map(scrub::parse_status);
        let (signal, exit_code) = status.map_or((String::new(), None), |s| (s.signal, s.exit_code));
        Self {
            schema: SCHEMA,
            component: scrub::component(&event.component),
            kind: Some(event.kind),
            // The minute is enough to order reports; the seconds are not needed.
            time_utc: utc_minute(now_secs),
            version: scrub::short(&env.version, 40),
            build_id: or_unknown(&scrub::short(&env.build_id, 40)),
            build_profile: scrub::short(&env.build_profile, 16),
            os: scrub::short(&host.os, 60),
            kernel: scrub::short(&host.kernel, 60),
            arch: scrub::short(&host.arch, 16),
            qt_version: scrub::short(&env.qt_version, 24),
            sandbox: scrub::short(&ctx.sandbox, 24),
            panic_location: event.location.as_deref().map_or_default(scrub::location),
            signal,
            exit_code,
            stack: event
                .backtrace
                .as_deref()
                .map_or_default(|b| scrub::stack(b, MAX_STACK_FRAMES)),
            log_tail: scrub::log_tail(log, MAX_LOG_LINES, false),
            accounts: ctx.accounts,
            accounts_connected: ctx.accounts_connected,
            processes: ctx
                .processes
                .iter()
                .take(16)
                .map(|(b, p)| (scrub::short(b, 24), scrub::short(p, 24)))
                .collect(),
        }
    }

    /// A report read back from a file: every string is cleaned again, so a file that was edited
    /// by hand cannot carry anything into a review or an upload that a report could not hold.
    pub fn sanitized(mut self) -> Self {
        self.schema = SCHEMA;
        self.component = scrub::component(&self.component);
        self.time_utc = scrub::short(&self.time_utc, 24);
        for s in [
            &mut self.version,
            &mut self.build_id,
            &mut self.build_profile,
            &mut self.os,
            &mut self.kernel,
            &mut self.arch,
            &mut self.qt_version,
            &mut self.sandbox,
            &mut self.signal,
        ] {
            *s = scrub::short(s, 60);
        }
        self.panic_location = scrub::location(&self.panic_location);
        self.stack = scrub::stack(&self.stack.join("\n"), MAX_STACK_FRAMES);
        self.log_tail = scrub::log_tail(&self.log_tail, MAX_LOG_LINES, false);
        self.processes.truncate(16);
        for (b, p) in &mut self.processes {
            *b = scrub::short(b, 24);
            *p = scrub::short(p, 24);
        }
        self
    }
}

/// The machine, as far as a report names it: the distribution's id and version, the kernel's
/// release, the CPU architecture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostInfo {
    pub os: String,
    pub kernel: String,
    pub arch: String,
}

impl HostInfo {
    /// Reads `/etc/os-release` (`ID` and `VERSION_ID` only) and `/proc/sys/kernel/osrelease`.
    pub fn detect() -> Self {
        let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        Self::from_texts(&os_release, &kernel)
    }

    pub fn from_texts(os_release: &str, kernel: &str) -> Self {
        let get = |key: &str| {
            os_release
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map_or_default(|v| v.trim().trim_matches('"').to_string())
        };
        let (id, version) = (get("ID"), get("VERSION_ID"));
        let os = [id.as_str(), version.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            os: or_unknown(&scrub::short(&os, 60)),
            kernel: or_unknown(&scrub::short(kernel.trim(), 60)),
            arch: std::env::consts::ARCH.to_string(),
        }
    }
}

// --- what the review shows and what is sent ------------------------------------------------

/// Which optional parts go into the payload. The rest is always there (and shown, locked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub stack: bool,
    pub log_tail: bool,
    pub states: bool,
    /// Host names of the person's servers (default off; from [`Settings::include_hosts`](crate::Settings)).
    pub hosts: bool,
}

impl Selection {
    pub fn new(include_hosts: bool) -> Self {
        Self {
            stack: true,
            log_tail: true,
            states: true,
            hosts: include_hosts,
        }
    }

    /// Switches one optional part by its field key; unknown and locked keys change nothing.
    pub fn set(&mut self, key: &str, on: bool) -> bool {
        match key {
            "stack" => self.stack = on,
            "log_tail" => self.log_tail = on,
            "states" => self.states = on,
            "hosts" => self.hosts = on,
            _ => return false,
        }
        true
    }
}

/// One row of the review checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The key (also the key of the JSON member, and of the label `crash-field-<key>`).
    pub key: &'static str,
    /// The value as it is sent, rendered as text (a list is one item per line).
    pub value: String,
    /// The person can untick it.
    pub optional: bool,
    pub included: bool,
}

/// The review: the checklist and the exact bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub fields: Vec<Field>,
    /// The bytes that are shown and sent: pretty JSON, UTF-8, at most [`MAX_REPORT_BYTES`].
    pub bytes: Vec<u8>,
}

impl Payload {
    /// `hosts` are the names of the person's servers; they are in the payload only when
    /// `selection.hosts` is set.
    pub fn build(report: &Report, selection: &Selection, hosts: &[String]) -> Self {
        let lines = |v: &[String]| v.join("\n");
        let processes = report
            .processes
            .iter()
            .map(|(b, p)| format!("{b}: {p}"))
            .collect::<Vec<_>>();
        let hosts: Vec<String> = hosts
            .iter()
            .map(|h| scrub::short(h, 253))
            .filter(|h| !h.is_empty())
            .take(16)
            .collect();
        let fields = vec![
            fixed("component", report.component.clone()),
            fixed(
                "kind",
                report.kind.map_or_default(EventKind::key).to_string(),
            ),
            fixed("time_utc", report.time_utc.clone()),
            fixed("version", report.version.clone()),
            fixed("build_id", report.build_id.clone()),
            fixed("build_profile", report.build_profile.clone()),
            fixed("os", report.os.clone()),
            fixed("kernel", report.kernel.clone()),
            fixed("arch", report.arch.clone()),
            fixed("qt_version", report.qt_version.clone()),
            fixed("sandbox", report.sandbox.clone()),
            fixed("panic_location", report.panic_location.clone()),
            fixed("signal", report.signal.clone()),
            fixed(
                "exit_code",
                report.exit_code.map_or_default(|c| c.to_string()),
            ),
            optional("stack", lines(&report.stack), selection.stack),
            optional("log_tail", lines(&report.log_tail), selection.log_tail),
            optional(
                "states",
                format!(
                    "accounts: {}\nconnected: {}\n{}",
                    report.accounts,
                    report.accounts_connected,
                    processes.join("\n")
                )
                .trim_end()
                .to_string(),
                selection.states,
            ),
            optional("hosts", lines(&hosts), selection.hosts),
        ];
        let bytes = render(report, selection, &hosts);
        Self { fields, bytes }
    }

    /// The bytes as text (they are UTF-8 by construction).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

fn fixed(key: &'static str, value: String) -> Field {
    Field {
        key,
        value,
        optional: false,
        included: true,
    }
}

fn optional(key: &'static str, value: String, included: bool) -> Field {
    Field {
        key,
        value,
        optional: true,
        included,
    }
}

/// The JSON that is shown and sent. Keys are in a fixed order; an excluded part is absent.
fn render(r: &Report, sel: &Selection, hosts: &[String]) -> Vec<u8> {
    let mut m = Map::new();
    m.insert("schema".into(), json!(r.schema));
    m.insert("component".into(), json!(r.component));
    m.insert("kind".into(), json!(r.kind.map(EventKind::key)));
    m.insert("time_utc".into(), json!(r.time_utc));
    m.insert("version".into(), json!(r.version));
    m.insert("build_id".into(), json!(r.build_id));
    m.insert("build_profile".into(), json!(r.build_profile));
    m.insert("os".into(), json!(r.os));
    m.insert("kernel".into(), json!(r.kernel));
    m.insert("arch".into(), json!(r.arch));
    m.insert("qt_version".into(), json!(r.qt_version));
    m.insert("sandbox".into(), json!(r.sandbox));
    m.insert("panic_location".into(), json!(r.panic_location));
    m.insert("signal".into(), json!(r.signal));
    m.insert("exit_code".into(), json!(r.exit_code));
    if sel.stack {
        m.insert("stack".into(), json!(r.stack));
    }
    if sel.log_tail {
        m.insert("log_tail".into(), json!(r.log_tail));
    }
    if sel.states {
        m.insert(
            "states".into(),
            json!({
                "accounts": r.accounts,
                "accounts_connected": r.accounts_connected,
                "processes": r.processes.iter().map(|(b, p)| json!({"backend": b, "state": p})).collect::<Vec<Value>>(),
            }),
        );
    }
    if sel.hosts {
        m.insert("hosts".into(), json!(hosts));
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default();
    text.push('\n');
    let mut bytes = text.into_bytes();
    if bytes.len() > MAX_REPORT_BYTES {
        // Cannot happen with the bounds above; if it does, a short note replaces the report.
        bytes = b"{\"schema\":1,\"error\":\"report too large\"}\n".to_vec();
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Report {
        let event = Event {
            component: "host:talk".into(),
            kind: EventKind::Signal,
            location: None,
            status: Some("signal: 31 (SIGSYS)".into()),
            backtrace: None,
        };
        Report::build(
            &event,
            &Environment {
                version: "0.1.0".into(),
                build_id: "abc1234".into(),
                build_profile: "release".into(),
                qt_version: "6.9.1".into(),
            },
            &Context {
                accounts: 2,
                accounts_connected: 1,
                processes: vec![("talk".into(), "restarting".into())],
                sandbox: "active".into(),
                hosts: vec!["chat.example.invalid".into()],
            },
            &HostInfo::from_texts(
                "ID=arch\nVERSION_ID=\"1\"\nPRETTY_NAME=\"Somebody's PC\"\n",
                "6.1.0-1\n",
            ),
            &["WARN something happened".into()],
            1_700_000_000,
        )
    }

    #[test]
    fn a_report_names_only_its_data_types() {
        let r = sample();
        assert_eq!(r.component, "host:talk");
        assert_eq!(r.signal, "SIGSYS (31)");
        assert_eq!(r.os, "arch 1");
        assert_eq!(r.kernel, "6.1.0-1");
        assert_eq!(r.time_utc, "2023-11-14T22:13Z");
        let p = Payload::build(&r, &Selection::new(false), &["chat.example.invalid".into()]);
        let text = p.text();
        assert!(
            !text.contains("chat.example.invalid"),
            "host names are off: {text}"
        );
        assert!(!text.contains("Somebody"), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v.get("hosts").is_none());
        assert_eq!(v["states"]["accounts"], 2);
        // The review shows the same values it sends.
        let keys: Vec<&str> = p.fields.iter().map(|f| f.key).collect();
        assert!(keys.contains(&"log_tail") && keys.contains(&"hosts"));
        let hosts = p.fields.iter().find(|f| f.key == "hosts").unwrap();
        assert!(!hosts.included && hosts.optional);
    }

    #[test]
    fn the_selection_decides_what_is_sent() {
        let r = sample();
        let mut sel = Selection::new(false);
        assert!(sel.set("hosts", true) && sel.set("log_tail", false));
        assert!(
            !sel.set("component", false),
            "a fixed field cannot be removed"
        );
        assert!(!sel.set("nonsense", true));
        let text = Payload::build(&r, &sel, &["chat.example.invalid".into()]).text();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["hosts"][0], "chat.example.invalid");
        assert!(v.get("log_tail").is_none());
        assert!(v.get("stack").is_some());
    }

    #[test]
    fn a_report_read_from_a_file_is_cleaned_again() {
        let mut r = sample();
        r.panic_location =
            "/home/someone/secret-project/crates/whinchat-gui/src/core/hub.rs:99".into();
        r.log_tail = vec!["Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789".into()];
        r.component = "../../etc/passwd".into();
        r.os = "x".repeat(10_000);
        let r = r.sanitized();
        assert_eq!(r.panic_location, "crates/whinchat-gui/src/core/hub.rs:99");
        assert!(!r.log_tail.join("").contains("abcdefghijkl"));
        assert_eq!(r.component, "unknown");
        assert!(r.os.chars().count() <= 60);
    }
}
