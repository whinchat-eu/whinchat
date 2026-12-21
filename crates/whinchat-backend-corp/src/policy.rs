// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The organization's policy (TASK-0501): a read-only JSON file an
//! administrator puts on the machine, which locks settings and turns
//! features off for every user of the app there.
//!
//! - Native packages read `/etc/whinchat/policy.json`.
//! - The Flatpak can't see the host's `/etc` (Flatpak reserves it), so it
//!   reads `/app/etc/whinchat/policy.json`, where the unmanaged extension
//!   `org.whinchat.Whinchat.Policy` is mounted (the way Firefox's and
//!   Chromium's Flatpaks take policies), else
//!   `/run/host/etc/whinchat/policy.json` when the admin granted `host-etc`.
//!
//! The file is read once for each backend instance (a snapshot, on first use),
//! and again only when [`reload`] is called. A key that's set locks that
//! setting to the value given; a key that's left out leaves the setting to
//! the user. Unknown keys and keys with a wrong value are ignored with a
//! warning (the policy report lists them); a file that isn't a
//! JSON object is ignored as a whole, with a warning in the log.
//! An example is in docs/security/policy.example.json.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use crate::instance::Scoped;

/// The schema version this version reads. A file with a newer one is still
/// read: the keys this the app knows apply, the rest are ignored with a
/// warning.
pub const SCHEMA_VERSION: u64 = 1;

/// Where native packages read the policy.
pub const SYSTEM_PATH: &str = "/etc/whinchat/policy.json";

/// Where the Flatpak reads it: its policy extension's mount point, then the
/// host's /etc when `--filesystem=host-etc` is granted.
pub const FLATPAK_PATHS: [&str; 2] = [
    "/app/etc/whinchat/policy.json",
    "/run/host/etc/whinchat/policy.json",
];

/// The log levels a policy may cap the app's logs at.
pub const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];

/// What "Open Word, `PowerPoint` and Excel files in" may be locked to.
pub const FILE_OPEN_IN: [&str; 3] = ["teams", "desktop", "web"];

/// The policy's settings. `None`: not managed, the user decides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    /// The update check (GitHub's releases API, at start and daily).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_check: Option<bool>,
    /// Better Together: Teams phones paired to this PC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub better_together: Option<bool>,
    /// Teams Rooms proximity (nearby rooms over Bluetooth), the room
    /// remote and automatic room-audio selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teams_rooms: Option<bool>,
    /// Only these apps (app IDs) may run, besides Teams' own core apps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_apps: Option<Vec<String>>,
    /// These apps (app IDs) may not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_apps: Option<Vec<String>>,
    /// Copilot and the app's other AI features.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copilot: Option<bool>,
    /// Optional connected experiences: GIF search (Giphy), GIFs shown from
    /// Giphy and third-party link previews.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected_experiences: Option<bool>,
    /// The most detailed level the app logs at (file and stderr).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_log_level: Option<String>,
    /// Settings ▸ Privacy ▸ Extended diagnostics data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extended_diagnostics: Option<bool>,
    /// Feedback and diagnostic data: the feedback form, call quality
    /// surveys and View Diagnostic Data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<bool>,
    /// Where Word, `PowerPoint` and Excel files open: teams, desktop or web.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_open_in: Option<String>,
    /// Which browser web links open in (a browser key from Settings ▸
    /// Files and links, such as "default" or "edge").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_browser: Option<String>,
    /// The download folder; a leading `~/` is the user's home.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_folder: Option<String>,
    /// Always ask where to save downloaded files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_download_location: Option<bool>,
    /// Start the app when the user signs in to the desktop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_start: Option<bool>,
    /// Only cameras whose name contains one of these (any case) are
    /// listed and opened; an empty list allows none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_cameras: Option<Vec<String>>,
    /// Only microphones whose name contains one of these (any case).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_microphones: Option<Vec<String>>,
    /// Personal Microsoft accounts (Teams for personal use) may sign in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personal_accounts: Option<bool>,
    /// Work accounts only from these tenants (directory IDs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_tenants: Option<Vec<String>>,
}

/// The policy as read: where from, and what was wrong with it.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    /// The file read; None when there is none.
    pub source: Option<PathBuf>,
    pub schema_version: Option<u64>,
    pub policy: Policy,
    pub warnings: Vec<String>,
}

/// Read a policy file's text. Err when it isn't a JSON object; otherwise
/// the policy, with a warning for each key that was ignored.
pub fn parse(text: &str) -> Result<(Policy, Option<u64>, Vec<String>), String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| "not a JSON object".to_string())?;
    let mut p = Policy::default();
    let mut warnings = Vec::new();
    let mut version = None;
    let bool_of = |k: &str, v: &serde_json::Value, w: &mut Vec<String>| {
        let b = v.as_bool();
        if b.is_none() {
            w.push(format!("{k}: expected true or false; ignored"));
        }
        b
    };
    let list_of = |k: &str, v: &serde_json::Value, w: &mut Vec<String>| {
        let list: Option<Vec<String>> = v.as_array().and_then(|a| {
            a.iter()
                .map(|x| x.as_str().map(|s| s.trim().to_lowercase()))
                .collect()
        });
        if list.is_none() {
            w.push(format!("{k}: expected a list of strings; ignored"));
        }
        list
    };
    let one_of = |k: &str, v: &serde_json::Value, allowed: &[&str], w: &mut Vec<String>| {
        let s = v.as_str().map(str::to_lowercase);
        match s {
            Some(s) if allowed.contains(&s.as_str()) => Some(s),
            _ => {
                w.push(format!(
                    "{k}: expected one of {}; ignored",
                    allowed.join(", ")
                ));
                None
            }
        }
    };
    for (k, v) in obj {
        let w = &mut warnings;
        match k.as_str() {
            "schemaVersion" => match v.as_u64() {
                Some(n) => {
                    if n > SCHEMA_VERSION {
                        w.push(format!(
                            "schemaVersion {n} is newer than this version reads ({SCHEMA_VERSION}); keys it doesn't know are ignored"
                        ));
                    }
                    version = Some(n);
                }
                None => w.push("schemaVersion: expected a number".into()),
            },
            "updateCheck" => p.update_check = bool_of(k, v, w),
            "betterTogether" => p.better_together = bool_of(k, v, w),
            "teamsRooms" => p.teams_rooms = bool_of(k, v, w),
            "copilot" => p.copilot = bool_of(k, v, w),
            "connectedExperiences" => p.connected_experiences = bool_of(k, v, w),
            "extendedDiagnostics" => p.extended_diagnostics = bool_of(k, v, w),
            "feedback" => p.feedback = bool_of(k, v, w),
            "askDownloadLocation" => p.ask_download_location = bool_of(k, v, w),
            "autoStart" => p.auto_start = bool_of(k, v, w),
            "personalAccounts" => p.personal_accounts = bool_of(k, v, w),
            "allowedApps" => p.allowed_apps = list_of(k, v, w),
            "blockedApps" => p.blocked_apps = list_of(k, v, w),
            "allowedCameras" => p.allowed_cameras = list_of(k, v, w),
            "allowedMicrophones" => p.allowed_microphones = list_of(k, v, w),
            "allowedTenants" => p.allowed_tenants = list_of(k, v, w),
            "maxLogLevel" => p.max_log_level = one_of(k, v, &LOG_LEVELS, w),
            "fileOpenIn" => p.file_open_in = one_of(k, v, &FILE_OPEN_IN, w),
            "linkBrowser" => match v.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s) => p.link_browser = Some(s.trim().to_string()),
                None => w.push(format!(
                    "{k}: expected a browser key such as \"default\"; ignored"
                )),
            },
            "downloadFolder" => match v.as_str() {
                Some(s) if s.starts_with('/') || s.starts_with("~/") => {
                    p.download_folder = Some(s.to_string());
                }
                _ => w.push(format!(
                    "{k}: expected an absolute path or one starting with ~/; ignored"
                )),
            },
            _ => w.push(format!("unknown key \"{k}\"; ignored")),
        }
    }
    if version.is_none() {
        warnings.push(format!("schemaVersion missing; read as {SCHEMA_VERSION}"));
    }
    Ok((p, version, warnings))
}

/// Read the policy at `path`: no file is no policy.
pub fn load_from(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::default(),
        Err(e) => {
            return Loaded {
                source: Some(path.to_path_buf()),
                warnings: vec![format!("couldn't read the policy: {e}")],
                ..Default::default()
            };
        }
    };
    let mut warnings = Vec::new();
    if let Ok(m) = std::fs::metadata(path) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if m.permissions().mode() & 0o022 != 0 {
            warnings.push("the policy file is writable by others than its owner".into());
        }
        if m.uid() != 0 && !in_flatpak() {
            warnings.push("the policy file isn't owned by root".into());
        }
    }
    match parse(&text) {
        Ok((policy, schema_version, w)) => {
            warnings.extend(w);
            Loaded {
                source: Some(path.to_path_buf()),
                schema_version,
                policy,
                warnings,
            }
        }
        Err(e) => {
            warnings.push(format!("the policy was ignored: {e}"));
            Loaded {
                source: Some(path.to_path_buf()),
                warnings,
                ..Default::default()
            }
        }
    }
}

/// Whether the app runs in the Flatpak sandbox.
fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// The policy files this version reads, first found wins. Test builds may name
/// another with `WHINCHAT_POLICY_FILE` (`crate::dev_env`); release builds can't.
pub fn paths() -> Vec<PathBuf> {
    if let Some(p) = crate::dev_env("WHINCHAT_POLICY_FILE") {
        return vec![PathBuf::from(p)];
    }
    if in_flatpak() {
        FLATPAK_PATHS.iter().map(PathBuf::from).collect()
    } else {
        vec![PathBuf::from(SYSTEM_PATH)]
    }
}

/// The policy snapshot of each backend instance: read on first use and kept
/// until [`reload`], so a change of the file moves no instance by itself and
/// an instance's answers do not depend on when another one started.
static SNAPSHOT: Scoped<RwLock<Option<Arc<Loaded>>>> = Scoped::new(|| RwLock::new(None));

fn read_files(paths: &[PathBuf]) -> Arc<Loaded> {
    Arc::new(
        paths
            .iter()
            .map(|p| load_from(p))
            .find(|l| l.source.is_some())
            .unwrap_or_default(),
    )
}

/// The current instance's policy snapshot, read on first use.
pub fn loaded() -> Arc<Loaded> {
    if let Some(l) = SNAPSHOT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return l.clone();
    }
    let mut slot = SNAPSHOT.write().unwrap_or_else(PoisonError::into_inner);
    slot.get_or_insert_with(|| read_files(&paths())).clone()
}

/// Reads the policy files again for the current instance and returns the
/// new snapshot (the next [`loaded`] and [`current`] see it).
pub fn reload() -> Arc<Loaded> {
    reload_from(&paths())
}

/// [`reload`] from `paths` (first found wins).
pub(crate) fn reload_from(paths: &[PathBuf]) -> Arc<Loaded> {
    let l = read_files(paths);
    *SNAPSHOT.write().unwrap_or_else(PoisonError::into_inner) = Some(l.clone());
    l
}

/// Log where the policy in force came from and what was ignored (once
/// logging is set up).
pub fn log_in_force() {
    let l = loaded();
    if let Some(src) = &l.source {
        tracing::info!(source = %src.display(), managed = !l.policy.is_empty(), "organization policy in force");
    }
    for w in &l.warnings {
        tracing::warn!("organization policy: {w}");
    }
}

/// The policy in force for the current instance (a copy of its snapshot).
pub fn current() -> Policy {
    loaded().policy.clone()
}

/// Why a sign-in is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRefusal {
    /// A personal account, where only work accounts may sign in.
    Personal,
    /// A work account from a tenant that isn't on the list.
    Tenant,
}

impl Policy {
    /// Whether anything is managed.
    pub fn is_empty(&self) -> bool {
        *self == Policy::default()
    }

    pub fn update_check_allowed(&self) -> bool {
        self.update_check != Some(false)
    }

    pub fn better_together_allowed(&self) -> bool {
        self.better_together != Some(false)
    }

    pub fn teams_rooms_allowed(&self) -> bool {
        self.teams_rooms != Some(false)
    }

    pub fn copilot_allowed(&self) -> bool {
        self.copilot != Some(false)
    }

    pub fn connected_experiences_allowed(&self) -> bool {
        self.connected_experiences != Some(false)
    }

    pub fn feedback_allowed(&self) -> bool {
        self.feedback != Some(false)
    }

    /// Whether the policy limits which apps may run (an allow or block
    /// list, or Copilot's app turned off): an app the app can't name is then
    /// not taken to be allowed.
    pub fn restricts_apps(&self) -> bool {
        self.allowed_apps.is_some()
            || self.blocked_apps.as_ref().is_some_and(|b| !b.is_empty())
            || !self.copilot_allowed()
    }

    /// Whether the app `id` may run. Teams' own core apps (Chat, Teams,
    /// Calendar, Calling, Files…) aren't governed by the app lists, as
    /// Teams' app permission policies don't govern them; Copilot's app goes
    /// with the Copilot switch.
    pub fn app_allowed(&self, id: &str, core: bool) -> bool {
        let id = id.trim().to_lowercase();
        if !self.copilot_allowed() && COPILOT_APP_IDS.contains(&id.as_str()) {
            return false;
        }
        if core {
            return true;
        }
        if self.blocked_apps.as_ref().is_some_and(|b| b.contains(&id)) {
            return false;
        }
        self.allowed_apps.as_ref().is_none_or(|a| a.contains(&id))
    }

    /// Whether a camera named `name` may be used.
    pub fn camera_allowed(&self, name: &str) -> bool {
        device_allowed(self.allowed_cameras.as_deref(), name)
    }

    /// Whether a microphone named `name` may be used.
    pub fn microphone_allowed(&self, name: &str) -> bool {
        device_allowed(self.allowed_microphones.as_deref(), name)
    }

    /// Whether an account may sign in: `personal` for a personal Microsoft
    /// account, `tenant` the work account's directory ID.
    pub fn account_allowed(
        &self,
        personal: bool,
        tenant: Option<&str>,
    ) -> Result<(), AccountRefusal> {
        if personal {
            return if self.personal_accounts == Some(false) {
                Err(AccountRefusal::Personal)
            } else {
                Ok(())
            };
        }
        match (&self.allowed_tenants, tenant) {
            (None, _) => Ok(()),
            (Some(list), Some(t)) if list.contains(&t.trim().to_lowercase()) => Ok(()),
            _ => Err(AccountRefusal::Tenant),
        }
    }

    /// The download folder the policy sets, with `~/` as `home`.
    pub fn download_folder_in(&self, home: Option<&Path>) -> Option<PathBuf> {
        let f = self.download_folder.as_deref()?;
        match f.strip_prefix("~/") {
            Some(rest) => home.map(|h| h.join(rest)),
            None => Some(PathBuf::from(f)),
        }
    }

    /// The device settings (desktop.json) the policy locks, with the value
    /// each is locked to, as desktop.json keeps them (text).
    pub fn locked_settings(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut m = serde_json::Map::new();
        let mut put = |k: &str, v: String| {
            m.insert(k.to_string(), serde_json::Value::String(v));
        };
        let yes = |b: bool| if b { "true" } else { "false" }.to_string();
        if self.update_check == Some(false) {
            // Public preview only changes what the check offers.
            put("publicPreview", yes(false));
        }
        if self.teams_rooms == Some(false) {
            put("pushToRoomAudio", yes(false));
        }
        if let Some(b) = self.extended_diagnostics {
            put("shouldPersistLogsIntoIDB", yes(b));
        }
        if self.feedback == Some(false) {
            put("callQualitySurvey", yes(false));
        }
        if let Some(v) = &self.file_open_in {
            put("fileOpenIn", v.clone());
        }
        if let Some(v) = &self.link_browser {
            put("linkBrowser", v.clone());
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if let Some(d) = self.download_folder_in(home.as_deref()) {
            put("downloadDir", d.display().to_string());
        }
        if let Some(b) = self.ask_download_location {
            put("askDownloadLocation", yes(b));
        }
        if let Some(b) = self.auto_start {
            put("autoStart", yes(b));
        }
        m
    }

    /// The account settings (kept by Microsoft with the user's Teams
    /// settings) the policy locks on this device: `(name, path)` as
    /// Settings changes them, with the value.
    pub fn locked_account_settings(&self) -> Vec<(&'static str, &'static str, serde_json::Value)> {
        let mut out = Vec::new();
        if let Some(b) = self.connected_experiences {
            out.push((
                "controllerConnectedServicesEnabled",
                "",
                serde_json::Value::String(if b { "true" } else { "false" }.into()),
            ));
        }
        if self.copilot == Some(false) {
            out.push((
                "userPersonalSettings",
                "messagingSettings.shouldShowMetaOSCopilotApp",
                serde_json::Value::Bool(false),
            ));
        }
        out
    }

    /// The tracing level filter for `maxLogLevel` (None: no ceiling).
    pub fn log_ceiling(&self) -> Option<tracing::level_filters::LevelFilter> {
        use tracing::level_filters::LevelFilter;
        Some(match self.max_log_level.as_deref()? {
            "error" => LevelFilter::ERROR,
            "warn" => LevelFilter::WARN,
            "info" => LevelFilter::INFO,
            "debug" => LevelFilter::DEBUG,
            _ => LevelFilter::TRACE,
        })
    }

    /// For Settings: what's managed, as JSON ({locked: {key: value},
    /// account: [{name, path, value}], features: {…}}).
    pub fn ui_json(&self) -> serde_json::Value {
        serde_json::json!({
            "managed": !self.is_empty(),
            "locked": self.locked_settings(),
            "account": self.locked_account_settings().into_iter().map(|(n, p, v)| serde_json::json!({"name": n, "path": p, "value": v})).collect::<Vec<_>>(),
            "updateCheck": self.update_check_allowed(),
            "betterTogether": self.better_together_allowed(),
            "teamsRooms": self.teams_rooms_allowed(),
            "copilot": self.copilot_allowed(),
            "connectedExperiences": self.connected_experiences_allowed(),
            "feedback": self.feedback_allowed(),
            "extendedDiagnostics": self.extended_diagnostics,
            "cameras": self.allowed_cameras.is_some(),
            "microphones": self.allowed_microphones.is_some(),
        })
    }
}

/// Microsoft 365 Copilot's app IDs (the app bar's Copilot, `BizChat`).
pub const COPILOT_APP_IDS: [&str; 1] = ["b5abf2ae-c16b-4310-8f8a-d3bcdb52f162"];

fn device_allowed(list: Option<&[String]>, name: &str) -> bool {
    let name = name.to_lowercase();
    list.is_none_or(|l| l.iter().any(|w| !w.is_empty() && name.contains(w.as_str())))
}

/// The policy report: the policy in force, where it came from,
/// and what was ignored, for administrators to check.
pub fn print_text(l: &Loaded) -> String {
    let mut out = String::new();
    match &l.source {
        None => {
            out.push_str("No organization policy: no policy file at ");
            out.push_str(
                &paths()
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" or "),
            );
            out.push('\n');
        }
        Some(src) => {
            out.push_str(&format!("Policy file: {}\n", src.display()));
            out.push_str(&format!(
                "Schema version: {} (this version reads {SCHEMA_VERSION})\n",
                l.schema_version
                    .map_or_else(|| "missing".into(), |v| v.to_string())
            ));
            let effective = serde_json::json!({
                "policy": l.policy,
                "lockedSettings": l.policy.locked_settings(),
            });
            out.push_str("In force:\n");
            out.push_str(&serde_json::to_string_pretty(&effective).unwrap_or_default());
            out.push('\n');
        }
    }
    for w in &l.warnings {
        out.push_str(&format!("Warning: {w}\n"));
    }
    out
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../docs/security/policy.example.json");

    #[test]
    fn the_documented_example_parses_without_warnings() {
        let (p, v, w) = parse(EXAMPLE).unwrap();
        assert_eq!(v, Some(SCHEMA_VERSION));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(p.update_check, Some(false));
        assert_eq!(p.personal_accounts, Some(false));
        assert!(!p.is_empty());
    }

    #[test]
    fn unknown_and_wrongly_typed_keys_are_ignored_with_a_warning() {
        let (p, _, w) = parse(
            r#"{"schemaVersion": 1, "updateCheck": "no", "betterTogether": false, "frobnicate": 1, "maxLogLevel": "loud", "allowedApps": [1]}"#,
        )
        .unwrap();
        assert_eq!(p.update_check, None);
        assert_eq!(p.better_together, Some(false));
        assert_eq!(p.max_log_level, None);
        assert_eq!(p.allowed_apps, None);
        assert_eq!(w.len(), 4, "{w:?}");
        assert!(w.iter().any(|x| x.contains("frobnicate")));
    }

    #[test]
    fn a_newer_or_missing_schema_version_warns_but_known_keys_apply() {
        let (p, v, w) = parse(r#"{"schemaVersion": 7, "copilot": false}"#).unwrap();
        assert_eq!(v, Some(7));
        assert!(!p.copilot_allowed());
        assert!(w[0].contains("newer"));
        let (_, v, w) = parse(r#"{"copilot": false}"#).unwrap();
        assert_eq!(v, None);
        assert!(w[0].contains("missing"));
    }

    #[test]
    fn a_file_that_isnt_an_object_is_refused() {
        assert!(parse("[1, 2]").is_err());
        assert!(parse("{not json").is_err());
    }

    #[test]
    fn a_broken_file_is_no_policy_with_a_warning_and_no_file_is_nothing() {
        let dir = std::env::temp_dir().join(format!("ost-policy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("policy.json");
        std::fs::write(&f, "{oops").unwrap();
        let l = load_from(&f);
        assert!(l.policy.is_empty());
        assert!(l.warnings.iter().any(|w| w.contains("ignored")));
        let none = load_from(&dir.join("absent.json"));
        assert!(none.source.is_none() && none.warnings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn locked_settings_map_the_policy_to_desktop_json_keys() {
        let (p, _, _) = parse(
            r#"{"schemaVersion":1,"updateCheck":false,"teamsRooms":false,"extendedDiagnostics":false,"feedback":false,"fileOpenIn":"web","linkBrowser":"default","downloadFolder":"/srv/dl","askDownloadLocation":true,"autoStart":false}"#,
        )
        .unwrap();
        let m = p.locked_settings();
        let get = |k: &str| {
            m.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("<none>")
                .to_string()
        };
        assert_eq!(get("publicPreview"), "false");
        assert_eq!(get("pushToRoomAudio"), "false");
        assert_eq!(get("shouldPersistLogsIntoIDB"), "false");
        assert_eq!(get("callQualitySurvey"), "false");
        assert_eq!(get("fileOpenIn"), "web");
        assert_eq!(get("linkBrowser"), "default");
        assert_eq!(get("downloadDir"), "/srv/dl");
        assert_eq!(get("askDownloadLocation"), "true");
        assert_eq!(get("autoStart"), "false");
        assert!(Policy::default().locked_settings().is_empty());
    }

    #[test]
    fn download_folder_expands_home() {
        let (p, _, _) = parse(r#"{"downloadFolder":"~/Work downloads"}"#).unwrap();
        assert_eq!(
            p.download_folder_in(Some(Path::new("/home/a"))),
            Some(PathBuf::from("/home/a/Work downloads"))
        );
        let (_, _, w) = parse(r#"{"downloadFolder":"relative/dir"}"#).unwrap();
        assert!(w.iter().any(|x| x.contains("downloadFolder")));
    }

    #[test]
    fn apps_allow_and_block_lists() {
        let (p, _, _) = parse(r#"{"allowedApps":["AAA"],"blockedApps":["bbb"]}"#).unwrap();
        assert!(p.app_allowed("aaa", false));
        assert!(!p.app_allowed("ccc", false));
        assert!(p.app_allowed("ccc", true), "core apps aren't governed");
        let (p, _, _) = parse(r#"{"blockedApps":["bbb"]}"#).unwrap();
        assert!(!p.app_allowed("BBB", false));
        assert!(p.app_allowed("ccc", false));
        let (p, _, _) = parse(r#"{"copilot":false}"#).unwrap();
        assert!(!p.app_allowed(COPILOT_APP_IDS[0], true));
        assert!(Policy::default().app_allowed(COPILOT_APP_IDS[0], false));
    }

    #[test]
    fn devices_by_name() {
        let (p, _, _) =
            parse(r#"{"allowedCameras":["logitech"],"allowedMicrophones":[]}"#).unwrap();
        assert!(p.camera_allowed("Logitech C920"));
        assert!(!p.camera_allowed("Integrated Camera"));
        assert!(!p.microphone_allowed("Anything"));
        assert!(Policy::default().camera_allowed("Integrated Camera"));
    }

    #[test]
    fn account_types_and_tenants() {
        let t = "00000000-0000-4000-8000-000000000004";
        let (p, _, _) = parse(&format!(
            r#"{{"personalAccounts":false,"allowedTenants":["{}"]}}"#,
            t.to_uppercase()
        ))
        .unwrap();
        assert_eq!(p.account_allowed(true, None), Err(AccountRefusal::Personal));
        assert_eq!(p.account_allowed(false, Some(t)), Ok(()));
        assert_eq!(
            p.account_allowed(false, Some("11111111-0000-4000-8000-000000000000")),
            Err(AccountRefusal::Tenant)
        );
        assert_eq!(p.account_allowed(false, None), Err(AccountRefusal::Tenant));
        // Tenants restrict work accounts only; personal ones follow
        // personalAccounts.
        let (p, _, _) = parse(&format!(r#"{{"allowedTenants":["{t}"]}}"#)).unwrap();
        assert_eq!(p.account_allowed(true, None), Ok(()));
        assert_eq!(Policy::default().account_allowed(true, None), Ok(()));
    }

    #[test]
    fn log_ceiling() {
        let (p, _, _) = parse(r#"{"maxLogLevel":"WARN"}"#).unwrap();
        assert_eq!(
            p.log_ceiling(),
            Some(tracing::level_filters::LevelFilter::WARN)
        );
        assert_eq!(Policy::default().log_ceiling(), None);
    }

    #[test]
    fn print_names_the_source_and_warnings() {
        let (policy, schema_version, warnings) =
            parse(r#"{"schemaVersion":1,"updateCheck":false,"x":1}"#).unwrap();
        let l = Loaded {
            source: Some(PathBuf::from("/etc/whinchat/policy.json")),
            schema_version,
            policy,
            warnings,
        };
        let t = print_text(&l);
        assert!(t.contains("Policy file: /etc/whinchat/policy.json"));
        assert!(t.contains("\"updateCheck\": false"));
        assert!(t.contains("\"publicPreview\": \"false\""));
        assert!(t.contains("Warning: unknown key \"x\""));
    }
}

#[cfg(test)]
#[path = "policy_more_tests.rs"]
mod more_tests;
