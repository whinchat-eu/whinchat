//! Export and import of the settings: one JSON file (`format`
//! `whinchat-settings`, `version` 1) with the GUI settings, the areas and the
//! metadata of the accounts.
//!
//! What a file never holds: tokens, passwords, keys, caches, messages, the
//! traffic log or the profile directories. The exporter writes only the fields
//! named here (an allow list, not a filter), and a test scans an export for
//! forbidden words. What an import never does: sign anybody in (accounts from
//! a file become placeholders that wait for a sign-in), remove or sign out an
//! account, or switch on `allowUnprotected`.
//!
//! The file can be written as plain JSON or encrypted: the same JSON inside an age file
//! (`agefile.rs`, passphrase mode, opens with the `age` tool). The importer tells the two
//! apart by the first line. A file is parsed in two layers: [`FileInfo`] (its version, the
//! entries this program does not know, which are ignored and listed), and [`select`] (which
//! sections of the preview the person wants).
//!
//! An import is two steps: [`plan`] works out what would change (and shows
//! it), applying it is the caller's business, in one step, after the person
//! agreed. The previous state is kept as a [`Backup`] for one undo.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use super::agefile::{self, Passphrase};
use super::settings::Settings;
use super::store::{self, AccountMeta, Area, StoreData};

pub const FORMAT: &str = "whinchat-settings";
pub const VERSION: u64 = 1;
/// The most an import reads of the settings themselves (the JSON text).
pub const MAX_BYTES: u64 = 256 * 1024;
/// The most an import reads of a file: the settings plus what the age format adds.
pub const MAX_FILE_BYTES: u64 = MAX_BYTES + 16 * 1024;
/// The steps that bring an older file up to [`VERSION`]: entry `n` changes the JSON of version
/// `n + 1` into version `n + 2`. There is no older version yet.
const MIGRATIONS: &[fn(&mut Value)] = &[];
static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
const BACKUP_FORMAT: &str = "whinchat-settings-backup";

/// Why a file was not used; the interface shows `settings-io-error-<key>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The file cannot be read.
    Unreadable,
    /// Over [`MAX_BYTES`].
    TooBig,
    /// Not JSON, or not a Whinchat settings file.
    NotOurs,
    /// A newer version than this one understands.
    TooNew,
    /// Nothing to undo.
    NoBackup,
    /// Writing failed.
    Write,
    /// An encrypted file and no passphrase yet.
    NeedPassphrase,
    /// The passphrase does not open the file.
    WrongPassphrase,
    /// A new file asks for a passphrase of at least [`agefile::MIN_PASSPHRASE_CHARS`] characters.
    WeakPassphrase,
    /// An age file this program cannot read (not a passphrase file, damaged header).
    AgeFormat,
    /// The file asks for more key work than an import allows.
    WorkFactor,
    /// The encrypted file is damaged or was changed.
    Corrupt,
    /// Not enough memory for the key work, or no random numbers.
    Resources,
    /// Every section of the preview is switched off.
    NothingSelected,
}

impl From<agefile::Error> for Error {
    fn from(e: agefile::Error) -> Self {
        match e {
            agefile::Error::NotAge | agefile::Error::Unsupported | agefile::Error::BadHeader => {
                Self::AgeFormat
            }
            agefile::Error::WorkFactor => Self::WorkFactor,
            agefile::Error::WrongPassphrase => Self::WrongPassphrase,
            agefile::Error::Corrupt => Self::Corrupt,
            agefile::Error::TooBig => Self::TooBig,
            agefile::Error::WeakPassphrase => Self::WeakPassphrase,
            agefile::Error::Resources => Self::Resources,
        }
    }
}

impl Error {
    pub fn key(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::TooBig => "too-big",
            Self::NotOurs => "not-ours",
            Self::TooNew => "too-new",
            Self::NoBackup => "no-backup",
            Self::Write => "write",
            Self::NeedPassphrase => "need-passphrase",
            Self::WrongPassphrase => "wrong-passphrase",
            Self::WeakPassphrase => "weak-passphrase",
            Self::AgeFormat => "age-format",
            Self::WorkFactor => "work-factor",
            Self::Corrupt => "corrupt",
            Self::Resources => "resources",
            Self::NothingSelected => "nothing-selected",
        }
    }
}

// ---- export ----

/// The text of an export of the given state.
pub fn export(settings: &Settings, store: &StoreData) -> String {
    let accounts: Vec<Value> = store
        .accounts
        .iter()
        .map(|m| {
            json!({
                "ref": m.id, "backend": m.backend, "server": m.server,
                "label": m.label, "abbr": m.abbr, "color": m.color, "area": m.area,
                "allowUnprotected": m.allow_unprotected,
                "readReceipts": m.read_receipts, "typingIndicator": m.typing_indicator,
                "disabledFeatures": m.disabled_features,
                "syncOut": m.sync_out, "syncIn": m.sync_in,
            })
        })
        .collect();
    // The alarm and the focus profiles name people, accounts and conversations of this
    // installation: they stay here, like the contact book.
    let mut gui = settings.to_value();
    if let Some(o) = gui.as_object_mut() {
        o.remove("alarm");
        o.remove("focus");
        // The recent emoji, the mutes and the unread marks of this computer stay here.
        o.remove("comfort");
        o.remove("windows");
        // The key chord and the call habits of this computer stay here too.
        o.remove("calls");
        // Whether this computer showed the first-start wizard is not a setting to carry over.
        o.remove("firstStartDone");
    }
    let v = json!({
        "format": FORMAT, "version": VERSION,
        "gui": gui,
        "areas": store.areas.iter().map(|a| json!({"id": a.id, "name": a.name})).collect::<Vec<_>>(),
        "accounts": accounts,
    });
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// An export as an age file under the passphrase (at least
/// [`agefile::MIN_PASSPHRASE_CHARS`] characters). The JSON text is wiped after use.
pub fn export_encrypted(
    settings: &Settings,
    store: &StoreData,
    passphrase: &Passphrase,
) -> Result<Vec<u8>, Error> {
    let text = zeroize::Zeroizing::new(export(settings, store));
    Ok(agefile::encrypt(text.as_bytes(), passphrase.as_str())?)
}

// ---- import: reading ----

/// What a file holds, checked and cleaned. Accounts are metadata only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub settings: Settings,
    pub areas: Vec<Area>,
    pub accounts: Vec<FileAccount>,
}

/// An account of a file: its metadata, and the id it had where it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAccount {
    pub source_ref: String,
    pub meta: AccountMeta,
}

/// Reads at most [`MAX_BYTES`] of a file (the plain-text reader; the program reads with
/// [`read_bytes`]).
#[cfg(test)]
pub fn read_file(path: &Path) -> Result<String, Error> {
    let f = std::fs::File::open(path).map_err(|_| Error::Unreadable)?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::Unreadable);
    }
    let mut buf = Vec::new();
    f.take(MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Error::Unreadable)?;
    if buf.len() as u64 > MAX_BYTES {
        return Err(Error::TooBig);
    }
    String::from_utf8(buf).map_err(|_| Error::NotOurs)
}

/// Reads at most [`MAX_FILE_BYTES`] of a regular file.
pub fn read_bytes(path: &Path) -> Result<Vec<u8>, Error> {
    // Looked at before it is opened: opening a FIFO would wait for a writer, a device could
    // block or never end.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(Error::Unreadable);
    }
    let f = std::fs::File::open(path).map_err(|_| Error::Unreadable)?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::Unreadable);
    }
    let mut buf = Vec::new();
    f.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Error::Unreadable)?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::TooBig);
    }
    Ok(buf)
}

/// Whether the bytes are an encrypted export (an age file).
pub fn is_encrypted(bytes: &[u8]) -> bool {
    agefile::is_age(bytes)
}

/// Reads a file's bytes, plain or encrypted. An encrypted file needs the passphrase
/// (`NeedPassphrase` without one); the decrypted text is wiped after it was parsed.
pub fn parse_bytes(
    bytes: &[u8],
    passphrase: Option<&Passphrase>,
    lang: Option<&str>,
) -> Result<(Parsed, FileInfo), Error> {
    parse_bytes_with(bytes, passphrase, false, lang)
}

/// [`parse_bytes`]; `cost_agreed`: the person allowed a file that needs more than 256 MiB for
/// its key (see [`agefile::import_cost`]).
pub fn parse_bytes_with(
    bytes: &[u8],
    passphrase: Option<&Passphrase>,
    cost_agreed: bool,
    lang: Option<&str>,
) -> Result<(Parsed, FileInfo), Error> {
    if is_encrypted(bytes) {
        let Some(p) = passphrase else {
            return Err(Error::NeedPassphrase);
        };
        // The work factor of the file is bounded (256 MiB, or 1 GiB once the person agreed)
        // before any key is derived.
        let limit = agefile::import_limit(cost_agreed);
        let plain = agefile::decrypt(bytes, p.as_str(), limit, MAX_BYTES as usize)?;
        let text = std::str::from_utf8(&plain).map_err(|_| Error::NotOurs)?;
        let (parsed, mut info) = parse_with_info(text, lang)?;
        info.encrypted = true;
        return Ok((parsed, info));
    }
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Error::TooBig);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::NotOurs)?;
    parse_with_info(text, lang)
}

/// What a file says about itself besides its settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileInfo {
    /// The version the file was written as (before it was brought up to [`VERSION`]).
    pub version: u64,
    /// Arrived as an encrypted file.
    pub encrypted: bool,
    /// How many entries the file has that this program does not know (they are ignored).
    pub unknown: usize,
    /// The first of their names, as `where.name`, shortened and without control characters.
    pub unknown_names: Vec<String>,
}

const KNOWN_TOP: &[&str] = &["format", "version", "gui", "areas", "accounts"];
const KNOWN_ACCOUNT: &[&str] = &[
    "ref",
    "backend",
    "server",
    "label",
    "abbr",
    "color",
    "area",
    "allowUnprotected",
    "readReceipts",
    "typingIndicator",
    "disabledFeatures",
    "syncOut",
    "syncIn",
];
/// The names of the unknown entries that are kept for display.
const MAX_UNKNOWN_NAMES: usize = 8;

/// A character that must not reach the preview from a foreign file: a control character, or an
/// invisible one that reorders or hides text (bidi controls, zero width, soft hyphen, BOM).
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{feff}')
        || ('\u{200b}'..='\u{200f}').contains(&c)
        || ('\u{202a}'..='\u{202e}').contains(&c)
        || ('\u{2060}'..='\u{206f}').contains(&c)
}

fn unknown_entries(v: &Value, known_gui: &Value) -> (usize, Vec<String>) {
    let (mut n, mut names) = (0, Vec::new());
    let mut note = |scope: &str, key: &str| {
        n += 1;
        if names.len() < MAX_UNKNOWN_NAMES {
            let key: String = key.chars().filter(|c| !is_hidden(*c)).take(40).collect();
            names.push(format!("{scope}.{key}"));
        }
    };
    if let Some(o) = v.as_object() {
        for k in o.keys().filter(|k| !KNOWN_TOP.contains(&k.as_str())) {
            note("file", k);
        }
    }
    if let (Some(o), Some(known)) = (
        v.get("gui").and_then(Value::as_object),
        known_gui.as_object(),
    ) {
        // What an export never holds is known but never imported: it counts as ignored too.
        for k in o.keys().filter(|k| {
            !known.contains_key(*k)
                || matches!(
                    k.as_str(),
                    "alarm" | "focus" | "comfort" | "windows" | "calls"
                )
        }) {
            note("gui", k);
        }
    }
    for a in array(v, "accounts") {
        if let Some(o) = a.as_object() {
            for k in o.keys().filter(|k| !KNOWN_ACCOUNT.contains(&k.as_str())) {
                note("accounts", k);
            }
        }
    }
    (n, names)
}

/// Brings the JSON of an older version up to the current one, one step at a time.
fn migrate_with(v: &mut Value, from: u64, steps: &[fn(&mut Value)]) {
    for step in steps
        .iter()
        .skip(usize::try_from(from.saturating_sub(1)).unwrap_or(usize::MAX))
    {
        step(v);
    }
}

/// Tolerant: unknown keys are ignored, a broken item is skipped, a wrong
/// value falls back to its default. Strict about identity: the format name
/// and the version.
#[cfg(test)]
pub fn parse(text: &str, lang: Option<&str>) -> Result<Parsed, Error> {
    parse_with_info(text, lang).map(|(p, _)| p)
}

/// [`parse`], and what the file says about itself.
pub fn parse_with_info(text: &str, lang: Option<&str>) -> Result<(Parsed, FileInfo), Error> {
    if text.len() as u64 > MAX_BYTES {
        return Err(Error::TooBig);
    }
    let v: Value = serde_json::from_str(text).map_err(|_| Error::NotOurs)?;
    if v.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(Error::NotOurs);
    }
    let version = v
        .get("version")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .ok_or(Error::NotOurs)?;
    if version > VERSION {
        return Err(Error::TooNew);
    }
    let mut v = v;
    migrate_with(&mut v, version, MIGRATIONS);
    let (unknown, unknown_names) = unknown_entries(&v, &Settings::defaults(None).to_value());
    let settings = Settings::from_value(v.get("gui").unwrap_or(&Value::Null), lang);
    let mut areas: Vec<Area> = Vec::new();
    for a in array(&v, "areas") {
        let id = a
            .get("id")
            .and_then(Value::as_str)
            .filter(|i| store::valid_name(i));
        let name = a
            .get("name")
            .and_then(Value::as_str)
            .and_then(store::clean_area_name);
        if let (Some(id), Some(name)) = (id, name)
            && areas.len() < store::MAX_AREAS
            && areas.iter().all(|x| x.id != id)
        {
            areas.push(Area {
                id: id.to_string(),
                name,
            });
        }
    }
    let mut accounts: Vec<FileAccount> = Vec::new();
    for a in array(&v, "accounts") {
        if let Some(acc) = parse_account(a, &areas)
            && accounts.len() < store::MAX_ACCOUNTS
        {
            accounts.push(acc);
        }
    }
    Ok((
        Parsed {
            settings,
            areas,
            accounts,
        },
        FileInfo {
            version,
            encrypted: false,
            unknown,
            unknown_names,
        },
    ))
}

fn array<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn parse_account(v: &Value, areas: &[Area]) -> Option<FileAccount> {
    let backend = v
        .get("backend")?
        .as_str()
        .filter(|b| store::valid_name(b))?;
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
    // Never a profile from a file: the placeholder gets its own.
    let mut m = AccountMeta::new(backend, "");
    m.placeholder = true;
    m.server = text("server").and_then(store::clean_server);
    m.label = text("label")
        .and_then(store::clean_label)
        .unwrap_or_default();
    m.color = text("color")
        .and_then(store::clean_color)
        .unwrap_or_default();
    m.abbr = text("abbr").and_then(store::clean_abbr).unwrap_or_default();
    m.area = text("area")
        .filter(|a| areas.iter().any(|x| x.id == *a))
        .map(str::to_string);
    m.allow_unprotected = flag("allowUnprotected", false);
    m.read_receipts = flag("readReceipts", true);
    m.typing_indicator = flag("typingIndicator", true);
    m.sync_out = flag("syncOut", false);
    m.sync_in = flag("syncIn", false);
    m.disabled_features = v
        .get("disabledFeatures")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|f| {
            !f.is_empty()
                && f.len() <= 64
                && f.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        })
        .take(store::MAX_FEATURES)
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    let source_ref = text("ref")
        .filter(|r| r.len() <= 140 && !r.chars().any(char::is_control))
        .unwrap_or_default()
        .to_string();
    Some(FileAccount {
        source_ref,
        meta: m,
    })
}

// ---- import: the plan ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Changed,
    Removed,
}

impl Change {
    pub fn key(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Removed => "removed",
        }
    }
}

/// One line of the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// `settings`, `areas` or `accounts`.
    pub group: &'static str,
    /// A setting's key (kebab case), an area's name or an account's label.
    pub name: String,
    pub change: Change,
    /// The old and the new value of a setting or an area name.
    pub from: String,
    pub to: String,
    /// The fields of an account that change, comma separated: `label`,
    /// `abbr`, `color`, `area`, `privacy`, `policy`, `sync`, `new`.
    pub fields: String,
}

/// What an import would do, and the state that would result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Item>,
    pub settings: Settings,
    pub store: StoreData,
    /// Accounts for which the file asked for `allowUnprotected` and did not
    /// get it: that is only ever switched on in the account's own settings.
    pub policy_refused: usize,
}

impl Plan {
    pub fn count(&self, c: Change) -> usize {
        self.items.iter().filter(|i| i.change == c).count()
    }
}

fn kebab(camel: &str) -> String {
    let mut out = String::new();
    for c in camel.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        // A group of settings (the notifications) is too long to show: "changed" says it.
        Value::Null | Value::Object(_) | Value::Array(_) => String::new(),
        other => other.to_string(),
    }
}

/// The accounts of a file against the ones that exist: by the id they had
/// (same installation), else by backend, server and label.
fn find_match(current: &[AccountMeta], taken: &[usize], fa: &FileAccount) -> Option<usize> {
    let free = |i: &usize| !taken.contains(i);
    (0..current.len())
        .filter(free)
        .find(|i| !fa.source_ref.is_empty() && current[*i].id == fa.source_ref)
        .or_else(|| {
            (0..current.len()).filter(free).find(|i| {
                let c = &current[*i];
                c.backend == fa.meta.backend
                    && c.server.as_deref().map(str::to_ascii_lowercase)
                        == fa.meta.server.as_deref().map(str::to_ascii_lowercase)
                    && !fa.meta.label.is_empty()
                    && c.label == fa.meta.label
            })
        })
}

/// The settings (JSON keys) an import would make less private: external content that loads
/// by itself, notifications that show their text, connections that need no quantum-safe
/// key exchange. The file cannot switch on anything that sends data unseen.
fn loosened_settings(cur: &Settings, new: &Settings) -> Vec<&'static str> {
    let mut out = Vec::new();
    if cur.require_quantum_safe && !new.require_quantum_safe {
        out.push("requireQuantumSafe");
    }
    if cur.load_external_on_click && !new.load_external_on_click {
        out.push("loadExternalOnClick");
    }
    if cur.notification_hide_content && !new.notification_hide_content {
        out.push("notificationHideContent");
    }
    if cur.calls_hide_ip && !new.calls_hide_ip {
        out.push("callsHideIp");
    }
    let areas = cur
        .notifications
        .areas
        .keys()
        .chain(new.notifications.areas.keys());
    if std::iter::once("")
        .chain(areas.map(String::as_str))
        .any(|a| {
            cur.notifications.for_area(a).hide_content
                && !new.notifications.for_area(a).hide_content
        })
    {
        out.push("notifications");
    }
    out
}

/// Works out what importing `file` into the current state changes.
/// `fresh_profile` hands out the (unused) profile name of a new placeholder.
pub fn plan(
    current: (&Settings, &StoreData),
    file: &Parsed,
    fresh_profile: &mut dyn FnMut() -> String,
) -> Plan {
    let (cur_settings, cur_store) = current;
    let mut items = Vec::new();

    // GUI settings: the file's, key by key.
    // What a file never carries (alarm, focus) stays as it is here.
    let mut file_ui = file.settings.ui.clone();
    file_ui.first_start_done = cur_settings.ui.first_start_done;
    let file_settings = Settings {
        ui: file_ui,
        alarm: cur_settings.alarm.clone(),
        focus: cur_settings.focus.clone(),
        comfort: cur_settings.comfort.clone(),
        windows: cur_settings.windows.clone(),
        calls: cur_settings.calls.clone(),
        ..file.settings.clone()
    };
    let (old, new) = (cur_settings.to_value(), file_settings.to_value());
    if let (Some(o), Some(n)) = (old.as_object(), new.as_object()) {
        let loose = loosened_settings(cur_settings, &file_settings);
        for (k, nv) in n {
            let ov = o.get(k).unwrap_or(&Value::Null);
            if ov != nv {
                items.push(Item {
                    group: "settings",
                    name: kebab(k),
                    change: Change::Changed,
                    from: shown(ov),
                    to: shown(nv),
                    // Less private than before: said on its own, as for an account.
                    fields: if loose.contains(&k.as_str()) {
                        "loosened".into()
                    } else {
                        String::new()
                    },
                });
            }
        }
    }

    // Areas: the file's set replaces the local one.
    for a in &file.areas {
        match cur_store.areas.iter().find(|x| x.id == a.id) {
            None => items.push(area_item(&a.name, Change::Added, "", &a.name)),
            Some(x) if x.name != a.name => {
                items.push(area_item(&a.name, Change::Changed, &x.name, &a.name));
            }
            Some(_) => {}
        }
    }
    for x in &cur_store.areas {
        if file.areas.iter().all(|a| a.id != x.id) {
            items.push(area_item(&x.name, Change::Removed, &x.name, ""));
        }
    }

    // Accounts: merged, never removed.
    let mut accounts = cur_store.accounts.clone();
    let mut taken: Vec<usize> = Vec::new();
    let mut policy_refused = 0;
    for fa in &file.accounts {
        let mut incoming = fa.meta.clone();
        #[allow(clippy::single_match_else)] // both arms are long and symmetric
        match find_match(&cur_store.accounts, &taken, fa) {
            Some(i) => {
                taken.push(i);
                let cur = &cur_store.accounts[i];
                let mut fields = Vec::new();
                let mut next = cur.clone();
                for (name, differs) in [
                    (
                        "label",
                        !incoming.label.is_empty() && incoming.label != cur.label,
                    ),
                    (
                        "abbr",
                        !incoming.abbr.is_empty() && incoming.abbr != cur.abbr,
                    ),
                    (
                        "color",
                        !incoming.color.is_empty() && incoming.color != cur.color,
                    ),
                    ("area", incoming.area != cur.area),
                    (
                        "privacy",
                        incoming.read_receipts != cur.read_receipts
                            || incoming.typing_indicator != cur.typing_indicator
                            || incoming.disabled_features != cur.disabled_features,
                    ),
                    (
                        "sync",
                        incoming.sync_out != cur.sync_out || incoming.sync_in != cur.sync_in,
                    ),
                ] {
                    if differs {
                        fields.push(name);
                    }
                }
                if !incoming.label.is_empty() {
                    next.label = std::mem::take(&mut incoming.label);
                }
                if !incoming.abbr.is_empty() {
                    next.abbr = std::mem::take(&mut incoming.abbr);
                }
                if !incoming.color.is_empty() {
                    next.color = std::mem::take(&mut incoming.color);
                }
                next.area = incoming.area.clone();
                next.read_receipts = incoming.read_receipts;
                next.typing_indicator = incoming.typing_indicator;
                next.disabled_features = incoming.disabled_features.clone();
                next.sync_out = incoming.sync_out;
                next.sync_in = incoming.sync_in;
                // Only ever tightened by a file.
                if incoming.allow_unprotected && !cur.allow_unprotected {
                    policy_refused += 1;
                } else if incoming.allow_unprotected != cur.allow_unprotected {
                    next.allow_unprotected = incoming.allow_unprotected;
                    fields.push("policy");
                }
                // Less private than before: said on its own, whichever field it came with.
                if (incoming.read_receipts && !cur.read_receipts)
                    || (incoming.typing_indicator && !cur.typing_indicator)
                    || cur
                        .disabled_features
                        .iter()
                        .any(|f| !incoming.disabled_features.contains(f))
                    || (incoming.sync_out && !cur.sync_out)
                    || (incoming.sync_in && !cur.sync_in)
                {
                    fields.push("loosened");
                }
                if !fields.is_empty() {
                    items.push(account_item(&next, Change::Changed, &fields.join(",")));
                }
                accounts[i] = next;
            }
            None => {
                if incoming.allow_unprotected {
                    policy_refused += 1;
                    incoming.allow_unprotected = false;
                }
                let profile = fresh_profile();
                incoming.id = store::account_id(&incoming.backend, &profile);
                incoming.profile = profile;
                incoming.placeholder = true;
                items.push(account_item(&incoming, Change::Added, "new"));
                accounts.push(incoming);
            }
        }
    }
    // An account refers only to an area that exists afterwards.
    for (i, m) in accounts.iter_mut().enumerate() {
        let was = m.area.clone();
        if m.area
            .as_ref()
            .is_some_and(|a| file.areas.iter().all(|x| x.id != *a))
        {
            m.area = None;
        }
        if was != m.area && i < cur_store.accounts.len() && !taken.contains(&i) {
            items.push(account_item(m, Change::Changed, "area"));
        }
    }
    Plan {
        items,
        settings: file_settings,
        store: StoreData {
            areas: file.areas.clone(),
            accounts,
        },
        policy_refused,
    }
}

fn area_item(name: &str, change: Change, from: &str, to: &str) -> Item {
    Item {
        group: "areas",
        name: name.to_string(),
        change,
        from: from.to_string(),
        to: to.to_string(),
        fields: String::new(),
    }
}

fn account_item(m: &AccountMeta, change: Change, fields: &str) -> Item {
    Item {
        group: "accounts",
        name: if m.label.is_empty() {
            m.backend.clone()
        } else {
            m.label.clone()
        },
        change,
        from: String::new(),
        to: String::new(),
        fields: fields.to_string(),
    }
}

// ---- the sections of an import ----

/// Which of the three sections of a file the person wants to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sections {
    pub settings: bool,
    pub areas: bool,
    pub accounts: bool,
}

impl Default for Sections {
    fn default() -> Self {
        Self {
            settings: true,
            areas: true,
            accounts: true,
        }
    }
}

impl Sections {
    /// Sets one section by its group name; `false` for an unknown name.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        match name {
            "settings" => self.settings = on,
            "areas" => self.areas = on,
            "accounts" => self.accounts = on,
            _ => return false,
        }
        true
    }

    pub fn any(self) -> bool {
        self.settings || self.areas || self.accounts
    }

    fn has(self, group: &str) -> bool {
        match group {
            "settings" => self.settings,
            "areas" => self.areas,
            "accounts" => self.accounts,
            _ => false,
        }
    }
}

/// The file with the sections that are switched off replaced by what exists now, so that
/// [`plan`] finds nothing to change there. Accounts that are switched off are left out
/// (an import never removes one).
pub fn select(file: &Parsed, current: (&Settings, &StoreData), sections: Sections) -> Parsed {
    Parsed {
        settings: if sections.settings {
            file.settings.clone()
        } else {
            current.0.clone()
        },
        areas: if sections.areas {
            file.areas.clone()
        } else {
            current.1.areas.clone()
        },
        accounts: if sections.accounts {
            file.accounts.clone()
        } else {
            Vec::new()
        },
    }
}

/// A file that was read and waits for the person to apply it or cancel.
#[derive(Debug, Clone)]
pub struct Pending {
    pub name: String,
    pub parsed: Parsed,
    pub info: FileInfo,
    pub sections: Sections,
}

/// What the preview shows besides the list: the file's own facts, which sections are on, and
/// how many changes each one has in the whole file.
pub struct Extra<'a> {
    pub info: &'a FileInfo,
    pub sections: Sections,
    /// Changes per section in the whole file: settings, areas, accounts.
    pub available: [usize; 3],
}

impl Plan {
    /// The number of changes per group: settings, areas, accounts.
    pub fn per_group(&self) -> [usize; 3] {
        ["settings", "areas", "accounts"]
            .map(|g| self.items.iter().filter(|i| i.group == g).count())
    }
}

// ---- what the interface is told ----

/// The JSON of `App.backupJson`. `state` is `idle`, `exported`, `preview`,
/// `applied`, `undone` or `failed` (then `error` is an [`Error::key`]).
pub fn view_json(
    state: &str,
    error: Option<Error>,
    file: &str,
    plan: Option<&Plan>,
    can_undo: bool,
) -> String {
    view_json_with(state, error, file, plan, can_undo, None)
}

/// [`view_json`] with the facts of the file and its sections (`encrypted`, `fileVersion`,
/// `currentVersion`, `unknown`, `unknownNames`, `sections`).
pub fn view_json_with(
    state: &str,
    error: Option<Error>,
    file: &str,
    plan: Option<&Plan>,
    can_undo: bool,
    extra: Option<&Extra<'_>>,
) -> String {
    let items: Vec<Value> = plan.map_or_else(Vec::new, |p| {
        p.items
            .iter()
            .map(|i| {
                json!({
                    "group": i.group, "name": i.name, "change": i.change.key(),
                    "from": i.from, "to": i.to, "fields": i.fields,
                })
            })
            .collect()
    });
    let count = |c| plan.map_or(0, |p| p.count(c));
    let facts = extra.map_or(Value::Null, |e| {
        let sec = |name: &str, i: usize| json!({"name": name, "on": e.sections.has(name), "changes": e.available[i]});
        json!({
            "encrypted": e.info.encrypted, "fileVersion": e.info.version,
            "currentVersion": VERSION, "unknown": e.info.unknown,
            "unknownNames": e.info.unknown_names,
            "sections": [sec("settings", 0), sec("areas", 1), sec("accounts", 2)],
        })
    });
    json!({
        // Every view differs from the one before, so the interface sees a repeated answer.
        "seq": SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        "facts": facts,
        "state": state, "error": error.map_or("", Error::key), "file": file,
        "counts": {
            "added": count(Change::Added), "changed": count(Change::Changed),
            "removed": count(Change::Removed),
        },
        "policyRefused": plan.map_or(0, |p| p.policy_refused),
        "items": items, "canUndo": can_undo,
    })
    .to_string()
}

// ---- the backup for one undo ----

/// The state before an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub settings: Settings,
    pub store: StoreData,
}

impl Backup {
    pub fn to_text(&self) -> String {
        let store: Value = serde_json::from_str(&self.store.to_json_string()).unwrap_or_default();
        let v = json!({
            "format": BACKUP_FORMAT, "version": 1,
            "settings": self.settings.to_value(), "store": store,
        });
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }

    /// Reads the undo copy as [`Backup::to_text`] wrote it: the whole settings and account
    /// store, so the bound is theirs, not that of an export.
    pub fn load(path: &Path, lang: Option<&str>) -> Option<Self> {
        let max = 2 * (super::settings::MAX_FILE + store::MAX_FILE);
        super::fsutil::read_bounded(path, max).and_then(|t| Self::from_text(&t, lang))
    }

    pub fn from_text(text: &str, lang: Option<&str>) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v.get("format")?.as_str()? != BACKUP_FORMAT {
            return None;
        }
        Some(Self {
            settings: Settings::from_value(v.get("settings")?, lang),
            store: StoreData::from_json_str(&v.get("store")?.to_string()),
        })
    }

    /// The state that undoing leads to: the settings and areas as they were,
    /// the accounts that existed then as they were, the accounts the import
    /// made (placeholders that did not exist) gone, and every account that
    /// came after it kept.
    pub fn undo_from(&self, current: &StoreData) -> StoreData {
        let mut accounts: Vec<AccountMeta> = Vec::new();
        for old in &self.store.accounts {
            if let Some(now) = current.accounts.iter().find(|m| m.id == old.id) {
                // Same account: its metadata as before; a running account stays running.
                let mut m = old.clone();
                m.placeholder = now.placeholder && old.placeholder;
                accounts.push(m);
            }
        }
        for now in &current.accounts {
            let known = self.store.accounts.iter().any(|m| m.id == now.id);
            if !known && !now.placeholder {
                let mut m = now.clone();
                if m.area
                    .as_ref()
                    .is_some_and(|a| self.store.areas.iter().all(|x| x.id != *a))
                {
                    m.area = None;
                }
                accounts.push(m);
            }
        }
        StoreData {
            areas: self.store.areas.clone(),
            accounts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(profile: &str, label: &str) -> AccountMeta {
        let mut m = AccountMeta::new("corp", profile);
        m.label = label.into();
        m.abbr = "AB".into();
        m.color = "#2563eb".into();
        m.server = Some("chat.example.invalid".into());
        m
    }

    fn sample() -> (Settings, StoreData) {
        let mut s = Settings::defaults(Some("en"));
        s.theme = "dark".into();
        s.notifications.close_to_tray = true;
        s.notifications.set_enabled("w", false);
        s.notifications
            .set_schedule("w", r#"[{"days":[1,2],"start":"22:00","end":"06:00"}]"#);
        let mut a = account("acct-1", "Work");
        a.area = Some("w".into());
        a.sync_out = true;
        a.disabled_features.insert("gifs".into());
        (
            s,
            StoreData {
                areas: vec![Area {
                    id: "w".into(),
                    name: "Work".into(),
                }],
                accounts: vec![a, account("acct-2", "Private")],
            },
        )
    }

    fn counter() -> impl FnMut() -> String {
        let mut n = 0;
        move || {
            n += 1;
            format!("ph-{n}")
        }
    }

    #[test]
    fn an_export_has_the_format_and_never_a_secret() {
        let (mut s, st) = sample();
        // The windows name conversations of this installation: they stay here.
        s.windows.set_open("acct-1", "secret-conversation-id", true);
        let text = export(&s, &st);
        assert!(!text.contains("secret-conversation-id") && !text.contains("windows"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (v["format"].as_str(), v["version"].as_u64()),
            (Some("whinchat-settings"), Some(1))
        );
        assert_only_allowed_keys(&text);
        // An export does not hold what this program does not know.
        assert_eq!(parse_with_info(&text, None).unwrap().1.unknown, 0);
    }

    /// Every key of an export, at every depth, is on the allow list, and none smells like a secret
    /// or like content (tokens, passwords, keys, caches, messages, drafts).
    fn assert_only_allowed_keys(text: &str) {
        let v: Value = serde_json::from_str(text).unwrap();
        // Every key of the file, at every depth, is on the allow list.
        let allowed: BTreeSet<&str> = [
            "format",
            "version",
            "gui",
            "areas",
            "accounts",
            "language",
            "theme",
            "accent",
            "requireQuantumSafe",
            "loadExternalOnClick",
            "notificationHideContent",
            "callsHideIp",
            "notifications",
            "closeToTray",
            "all",
            "enabled",
            "hideContent",
            "schedule",
            "days",
            "start",
            "end",
            "fontScale",
            "compact",
            "showAbbr",
            "restoreWindows",
            "formatBar",
            "split",
            "splitRatio",
            "sendMode",
            "reducedMotion",
            "id",
            "name",
            "ref",
            "backend",
            "server",
            "label",
            "abbr",
            "color",
            "area",
            "allowUnprotected",
            "readReceipts",
            "typingIndicator",
            "disabledFeatures",
            "syncOut",
            "syncIn",
        ]
        .into();
        fn keys(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Object(m) => {
                    for (k, x) in m {
                        out.push(k.clone());
                        keys(x, out);
                    }
                }
                Value::Array(a) => a.iter().for_each(|x| keys(x, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        keys(&v, &mut found);
        for k in &found {
            assert!(
                allowed.contains(k.as_str()),
                "key {k} is not on the allow list"
            );
        }
        // And no key or word that smells like a secret or like content.
        let lower = text.to_ascii_lowercase();
        for bad in [
            "token",
            "password",
            "secret",
            "passwd",
            "credential",
            "cookie",
            "apikey",
            "api_key",
            "private",
            "bearer",
            "session",
            "message",
            "cache",
            "traffic",
            "profile",
            "keyring",
            "refresh",
        ] {
            assert!(
                !found.iter().any(|k| k.to_ascii_lowercase().contains(bad)),
                "key with {bad}"
            );
        }
        assert!(!lower.contains("\"profile\""));
    }

    #[test]
    fn what_was_exported_comes_back_through_import() {
        let (s, st) = sample();
        let parsed = parse(&export(&s, &st), Some("en")).unwrap();
        assert_eq!(parsed.settings, done(&s));
        assert_eq!(parsed.areas, st.areas);
        assert_eq!(parsed.accounts.len(), 2);
        assert_eq!(parsed.accounts[0].source_ref, "corp:acct-1");
        assert!(parsed.accounts[0].meta.sync_out);
        assert!(parsed.accounts[0].meta.disabled_features.contains("gifs"));
        // Into the same state: nothing changes.
        let p = plan((&s, &st), &parsed, &mut counter());
        assert!(p.items.is_empty(), "{:?}", p.items);
        assert_eq!(p.store.accounts, st.accounts);
    }

    #[test]
    fn the_comfort_lists_stay_on_this_computer_through_export_and_import() {
        let (mut s, st) = sample();
        s.comfort.use_emoji("☕");
        s.comfort.set_marked_unread("corp:acct-1|c1", true);
        let text = export(&s, &st);
        assert!(!text.contains("comfort") && !text.contains("☕") && !text.contains("c1"));
        // An import leaves the lists of this computer alone.
        let parsed = parse(&text, Some("en")).unwrap();
        let p = plan((&s, &st), &parsed, &mut counter());
        assert_eq!(p.settings.comfort, s.comfort);
    }

    #[test]
    fn unknown_versions_and_foreign_files_are_refused() {
        let p = |t: &str| parse(t, None);
        assert_eq!(p("not json"), Err(Error::NotOurs));
        assert_eq!(p("[]"), Err(Error::NotOurs));
        assert_eq!(p(r#"{"format":"other","version":1}"#), Err(Error::NotOurs));
        assert_eq!(p(r#"{"format":"whinchat-settings"}"#), Err(Error::NotOurs));
        assert_eq!(
            p(r#"{"format":"whinchat-settings","version":0}"#),
            Err(Error::NotOurs)
        );
        assert_eq!(
            p(r#"{"format":"whinchat-settings","version":"1"}"#),
            Err(Error::NotOurs)
        );
        assert_eq!(
            p(r#"{"format":"whinchat-settings","version":2}"#),
            Err(Error::TooNew)
        );
        assert!(p(r#"{"format":"whinchat-settings","version":1}"#).is_ok());
        let big = format!(
            r#"{{"format":"whinchat-settings","version":1,"x":"{}"}}"#,
            "a".repeat(300_000)
        );
        assert_eq!(p(&big), Err(Error::TooBig));
    }

    #[test]
    fn reading_is_bounded_and_tolerant() {
        let dir = super::super::settings::temp_dir("backup-read");
        let f = dir.join("big.json");
        std::fs::write(&f, vec![b' '; (MAX_BYTES + 1) as usize]).unwrap();
        assert_eq!(read_file(&f), Err(Error::TooBig));
        assert_eq!(read_file(&dir.join("none.json")), Err(Error::Unreadable));
        assert_eq!(read_file(&dir), Err(Error::Unreadable));
        std::fs::write(&f, [0xff, 0xfe]).unwrap();
        assert_eq!(read_file(&f), Err(Error::NotOurs));
        // Broken parts are skipped, the rest is used.
        let text = r#"{"format":"whinchat-settings","version":1,"future":{"x":1},
          "gui":{"theme":"neon","language":"de","accent":"nope","requireQuantumSafe":"yes"},
          "areas":[{"id":"../x","name":"Bad"},{"id":"a1","name":"Good"},{"id":"a1","name":"Twice"}],
          "accounts":[
            {"backend":"corp","label":"  Ok  ","color":"red","abbr":"abcd","area":"gone","syncOut":"yes"},
            {"backend":"../x"}, "junk", {"label":"no backend"}]}"#;
        let p = parse(text, Some("en")).unwrap();
        assert_eq!(p.settings.language, "de");
        assert_eq!(p.settings.theme, "system");
        assert_eq!(p.areas.len(), 1);
        assert_eq!(p.accounts.len(), 1);
        let m = &p.accounts[0].meta;
        assert_eq!(
            (m.label.as_str(), m.color.as_str(), m.abbr.as_str()),
            ("Ok", "", "")
        );
        assert!(m.area.is_none() && !m.sync_out);
    }

    #[test]
    fn counts_are_bounded() {
        let accounts: Vec<Value> = (0..100)
            .map(|i| json!({"backend":"corp","label":format!("a{i}")}))
            .collect();
        let areas: Vec<Value> = (0..50)
            .map(|i| json!({"id":format!("a{i}"),"name":"x"}))
            .collect();
        let t = json!({"format":FORMAT,"version":1,"accounts":accounts,"areas":areas}).to_string();
        let p = parse(&t, None).unwrap();
        assert_eq!(
            (p.accounts.len(), p.areas.len()),
            (store::MAX_ACCOUNTS, store::MAX_AREAS)
        );
    }

    #[test]
    fn the_preview_names_what_is_added_changed_and_removed() {
        let (cur_s, cur_st) = sample();
        let file = Parsed {
            settings: Settings {
                theme: "light".into(),
                language: "de".into(),
                ..cur_s.clone()
            },
            areas: vec![
                Area {
                    id: "w".into(),
                    name: "Job".into(),
                },
                Area {
                    id: "n".into(),
                    name: "New".into(),
                },
            ],
            accounts: vec![
                FileAccount {
                    source_ref: "corp:acct-1".into(),
                    meta: {
                        let mut m = account("", "Work");
                        m.area = Some("n".into());
                        m.sync_out = false;
                        m
                    },
                },
                FileAccount {
                    source_ref: "corp:elsewhere".into(),
                    meta: account("", "From another machine"),
                },
            ],
        };
        let p = plan((&cur_s, &cur_st), &file, &mut counter());
        let find = |g: &str, n: &str| p.items.iter().find(|i| i.group == g && i.name == n);
        let theme = find("settings", "theme").unwrap();
        assert_eq!(
            (theme.change, theme.from.as_str(), theme.to.as_str()),
            (Change::Changed, "dark", "light")
        );
        assert!(find("settings", "language").is_some());
        assert!(
            find("settings", "accent").is_none(),
            "unchanged is not listed"
        );
        assert_eq!(find("areas", "Job").unwrap().change, Change::Changed);
        assert_eq!(find("areas", "New").unwrap().change, Change::Added);
        let work = find("accounts", "Work").unwrap();
        assert_eq!(work.change, Change::Changed);
        assert!(
            work.fields.contains("area")
                && work.fields.contains("sync")
                && work.fields.contains("privacy")
        );
        let new = find("accounts", "From another machine").unwrap();
        assert_eq!((new.change, new.fields.as_str()), (Change::Added, "new"));
        // The account that is not in the file stays, untouched except for a vanished area.
        assert_eq!(p.store.accounts.len(), 3);
        assert_eq!(p.store.accounts[1], cur_st.accounts[1]);
        // The new one is a placeholder with a profile of our own.
        let ph = &p.store.accounts[2];
        assert!(ph.placeholder && ph.profile == "ph-1" && ph.id == "corp:ph-1");
        assert_eq!(p.count(Change::Added), 2);
        assert_eq!(p.count(Change::Changed), 4);
        // Removing an area is listed.
        let file2 = Parsed {
            areas: Vec::new(),
            accounts: Vec::new(),
            ..file
        };
        let p2 = plan((&cur_s, &cur_st), &file2, &mut counter());
        assert_eq!(find2(&p2, "areas", "Work").unwrap().change, Change::Removed);
        assert!(p2.store.accounts.iter().all(|m| m.area.is_none()));
        assert_eq!(p2.store.accounts.len(), 2, "accounts are never removed");
        assert_eq!(p2.count(Change::Removed), 1);
    }

    fn find2<'a>(p: &'a Plan, g: &str, n: &str) -> Option<&'a Item> {
        p.items.iter().find(|i| i.group == g && i.name == n)
    }

    #[test]
    fn the_preview_flags_what_a_file_makes_less_private() {
        let (s, mut st) = sample();
        st.accounts[0].sync_out = false;
        let mut tight = st.clone();
        tight.accounts[0].read_receipts = false;
        tight.accounts[0].typing_indicator = false;
        tight.accounts[0].disabled_features = ["reactions".to_string()].into();
        let loosened = |cur: &StoreData, change: &dyn Fn(&mut AccountMeta)| {
            let mut file = parse(&export(&s, cur), None).unwrap();
            change(&mut file.accounts[0].meta);
            let p = plan((&s, cur), &file, &mut counter());
            p.items
                .iter()
                .find(|i| i.group == "accounts")
                .is_some_and(|i| i.fields.split(',').any(|f| f == "loosened"))
        };
        assert!(loosened(&tight, &|m| m.read_receipts = true));
        assert!(loosened(&tight, &|m| m.typing_indicator = true));
        assert!(loosened(&tight, &|m| m.disabled_features.clear()));
        assert!(loosened(&st, &|m| m.sync_out = true));
        assert!(loosened(&st, &|m| m.sync_in = true));
        // The other way round, and a change of the name, are not flagged.
        assert!(!loosened(&st, &|m| m.read_receipts = false));
        assert!(!loosened(&st, &|m| {
            m.disabled_features.insert("reactions".into());
        }));
        assert!(!loosened(&st, &|m| m.label = "Renamed".into()));
    }

    #[test]
    fn the_preview_flags_settings_that_a_file_makes_less_private() {
        let (mut s, st) = sample();
        s.require_quantum_safe = true;
        s.load_external_on_click = true;
        s.notification_hide_content = true;
        s.calls_hide_ip = true;
        s.notifications.all.hide_content = true;
        let flagged = |change: &dyn Fn(&mut Settings)| -> Vec<String> {
            let mut file = parse(&export(&s, &st), None).unwrap();
            change(&mut file.settings);
            let p = plan((&s, &st), &file, &mut counter());
            p.items
                .iter()
                .filter(|i| i.group == "settings" && i.fields == "loosened")
                .map(|i| i.name.clone())
                .collect()
        };
        assert_eq!(
            flagged(&|f| f.require_quantum_safe = false),
            ["require-quantum-safe"]
        );
        assert_eq!(
            flagged(&|f| f.load_external_on_click = false),
            ["load-external-on-click"]
        );
        assert_eq!(
            flagged(&|f| f.notification_hide_content = false),
            ["notification-hide-content"]
        );
        assert_eq!(flagged(&|f| f.calls_hide_ip = false), ["calls-hide-ip"]);
        assert_eq!(
            flagged(&|f| f.notifications.all.hide_content = false),
            ["notifications"]
        );
        // Tightening, or a change of something harmless, is a change but not flagged.
        assert!(flagged(&|f| f.theme = "dark".into()).is_empty());
        let mut loose = s.clone();
        loose.load_external_on_click = false;
        let file = parse(&export(&s, &st), None).unwrap();
        let p = plan((&loose, &st), &file, &mut counter());
        let item = p.items.iter().find(|i| i.name == "load-external-on-click");
        assert!(item.is_some_and(|i| i.fields.is_empty()));
    }

    #[test]
    fn a_file_never_switches_unprotected_connections_on() {
        let (s, st) = sample();
        let mut file = parse(&export(&s, &st), None).unwrap();
        file.accounts[0].meta.allow_unprotected = true;
        file.accounts.push(FileAccount {
            source_ref: String::new(),
            meta: {
                let mut m = account("", "Third");
                m.allow_unprotected = true;
                m
            },
        });
        let p = plan((&s, &st), &file, &mut counter());
        assert_eq!(p.policy_refused, 2);
        assert!(p.store.accounts.iter().all(|m| !m.allow_unprotected));
        // Tightening is applied.
        let mut st2 = st.clone();
        st2.accounts[0].allow_unprotected = true;
        let file = parse(&export(&s, &st), None).unwrap();
        let p = plan((&s, &st2), &file, &mut counter());
        assert!(!p.store.accounts[0].allow_unprotected);
        assert!(p.items[0].fields.contains("policy"));
    }

    #[test]
    fn the_same_account_is_found_by_server_and_label_when_the_id_differs() {
        let (s, st) = sample();
        let mut file = parse(&export(&s, &st), None).unwrap();
        for a in &mut file.accounts {
            a.source_ref = "corp:other-machine".into();
        }
        file.accounts[0].meta.abbr = "ZZ".into();
        let p = plan((&s, &st), &file, &mut counter());
        assert_eq!(p.count(Change::Added), 0, "{:?}", p.items);
        assert_eq!(p.store.accounts[0].abbr, "ZZ");
        assert_eq!(p.store.accounts[0].id, "corp:acct-1");
    }

    #[test]
    fn undo_restores_the_state_before_and_keeps_later_accounts() {
        let (s, st) = sample();
        let backup = Backup {
            settings: s.clone(),
            store: st.clone(),
        };
        let text = backup.to_text();
        assert_eq!(Backup::from_text(&text, Some("en")), Some(backup.clone()));
        assert!(Backup::from_text("{}", None).is_none());
        // A large settings file (many long keys of marked conversations) reads back after a restart.
        let mut big = backup.clone();
        for i in 0..500 {
            big.settings
                .comfort
                .marked_unread
                .insert(format!("{i:03}{}", "\"".repeat(600)));
        }
        let dir = super::super::settings::temp_dir("backup-undo-big");
        let path = dir.join("settings-backup.json");
        std::fs::write(&path, big.to_text()).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 2 * MAX_BYTES);
        assert!(Backup::load(&path, Some("en")).is_some());
        // An import changed things and added a placeholder; later an account was added by hand.
        let file = Parsed {
            settings: s.clone(),
            areas: Vec::new(),
            accounts: vec![FileAccount {
                source_ref: String::new(),
                meta: account("", "Imported"),
            }],
        };
        let mut after = plan((&s, &st), &file, &mut counter()).store;
        after.accounts.push(account("acct-3", "Signed in later"));
        let undone = backup.undo_from(&after);
        assert_eq!(undone.areas, st.areas);
        let ids: Vec<_> = undone.accounts.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["corp:acct-1", "corp:acct-2", "corp:acct-3"]);
        assert_eq!(
            undone.accounts[0], st.accounts[0],
            "area and flags as before"
        );
    }

    const PASS: &str = "correct horse battery staple";

    fn pass(p: &str) -> Passphrase {
        Passphrase::new(p.to_string())
    }

    /// A file never carries the first-start flag; reading one counts as done.
    fn done(s: &Settings) -> Settings {
        let mut s = s.clone();
        s.ui.first_start_done = true;
        s
    }

    #[test]
    fn an_encrypted_export_is_an_age_file_with_the_same_content_and_only_allowed_keys() {
        let (s, st) = sample();
        let bytes = export_encrypted(&s, &st, &pass(PASS)).unwrap();
        assert!(is_encrypted(&bytes) && !is_encrypted(export(&s, &st).as_bytes()));
        // Nothing of the content shows in the file.
        let raw = String::from_utf8_lossy(&bytes).to_lowercase();
        for word in ["work", "dark", "chat.example.invalid", "gifs", "theme"] {
            assert!(!raw.contains(word), "{word}");
        }
        let plain = agefile::decrypt(&bytes, PASS, agefile::MAX_LOG_N, 1 << 20).unwrap();
        assert_eq!(std::str::from_utf8(&plain).unwrap(), export(&s, &st));
        assert_only_allowed_keys(std::str::from_utf8(&plain).unwrap());
        // Reading it back gives the settings that were written.
        let (parsed, info) = parse_bytes(&bytes, Some(&pass(PASS)), Some("en")).unwrap();
        assert_eq!(parsed.settings, done(&s));
        assert!(info.encrypted && info.version == 1 && info.unknown == 0);
        // Too weak a passphrase makes no file.
        for weak in ["", "short", "12345678901"] {
            assert_eq!(
                export_encrypted(&s, &st, &pass(weak)),
                Err(Error::WeakPassphrase)
            );
        }
    }

    #[test]
    fn an_encrypted_file_needs_the_right_passphrase_and_is_never_read_as_text() {
        let (s, st) = sample();
        let bytes = export_encrypted(&s, &st, &pass(PASS)).unwrap();
        assert_eq!(
            parse_bytes(&bytes, None, None).unwrap_err(),
            Error::NeedPassphrase
        );
        assert_eq!(
            parse_bytes(&bytes, Some(&pass("another passphrase")), None).unwrap_err(),
            Error::WrongPassphrase
        );
        // Anything that is damaged is refused, not half read.
        for cut in [10, 60, bytes.len() / 2, bytes.len() - 1] {
            assert!(
                parse_bytes(&bytes[..cut], Some(&pass(PASS)), None).is_err(),
                "{cut}"
            );
        }
        for at in 0..bytes.len() {
            let mut t = bytes.clone();
            t[at] ^= 0x01;
            // The work factor digit may now ask for more than a test wants: cap it by the file.
            if let Ok(h) = agefile::parse_header(&t)
                && h.log_n > 12
            {
                assert_eq!(
                    parse_bytes(&t, Some(&pass(PASS)), None).unwrap_err(),
                    Error::WorkFactor
                );
                continue;
            }
            assert!(
                parse_bytes(&t, Some(&pass(PASS)), None).is_err(),
                "byte {at}"
            );
        }
        // The text inside must be ours: a foreign or too new file in a valid age file is refused.
        let inside = |text: &str| {
            let b = agefile::encrypt(text.as_bytes(), PASS).unwrap();
            parse_bytes(&b, Some(&pass(PASS)), None).unwrap_err()
        };
        assert_eq!(inside("{}"), Error::NotOurs);
        assert_eq!(
            inside(r#"{"format":"whinchat-settings","version":2}"#),
            Error::TooNew
        );
        assert_eq!(inside("not json"), Error::NotOurs);
        let huge = format!(
            r#"{{"format":"whinchat-settings","version":1,"x":"{}"}}"#,
            "a".repeat(300_000)
        );
        assert_eq!(
            inside(&huge),
            Error::TooBig,
            "the plain text is bounded too"
        );
        // The plain path: too big, and not text.
        assert_eq!(
            parse_bytes(&vec![b' '; MAX_BYTES as usize + 1], None, None).unwrap_err(),
            Error::TooBig
        );
        assert_eq!(
            parse_bytes(&[0xff, 0xfe], None, None).unwrap_err(),
            Error::NotOurs
        );
        // A work factor above the import limit is refused as it is read, without the key work.
        for n in [
            agefile::QUIET_LOG_N + 1,
            agefile::IMPORT_MAX_LOG_N + 1,
            agefile::MAX_LOG_N,
        ] {
            let mut t = bytes.clone();
            let h = agefile::parse_header(&t).unwrap();
            let text = String::from_utf8_lossy(&t[..h.body]).replacen(
                &format!(" {}\n", h.log_n),
                &format!(" {n}\n"),
                1,
            );
            let mut patched = text.into_bytes();
            patched.extend_from_slice(&t.split_off(h.body));
            let started = std::time::Instant::now();
            assert_eq!(
                parse_bytes(&patched, Some(&pass("some other passphrase")), None).unwrap_err(),
                Error::WorkFactor,
                "log_n {n}"
            );
            assert!(started.elapsed() < std::time::Duration::from_secs(1), "{n}");
        }
        const { assert!(agefile::ENCRYPT_LOG_N <= agefile::QUIET_LOG_N) };
        assert_eq!(agefile::memory_mib(agefile::ENCRYPT_LOG_N), 128);
        // A work factor of 23 is refused as it is read, without the key work.
        let mut t = bytes.clone();
        let h = agefile::parse_header(&t).unwrap();
        let text =
            String::from_utf8_lossy(&t[..h.body]).replacen(&format!(" {}\n", h.log_n), " 23\n", 1);
        let mut patched = text.into_bytes();
        patched.extend_from_slice(&t.split_off(h.body));
        assert_eq!(
            parse_bytes(&patched, Some(&pass(PASS)), None).unwrap_err(),
            Error::WorkFactor
        );
    }

    #[test]
    fn files_are_read_with_a_bound() {
        let dir =
            std::env::temp_dir().join(format!("whinchat-backup-bound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big");
        std::fs::write(&big, vec![0u8; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(read_bytes(&big).unwrap_err(), Error::TooBig);
        let ok = dir.join("ok");
        std::fs::write(&ok, vec![0u8; MAX_FILE_BYTES as usize]).unwrap();
        assert_eq!(read_bytes(&ok).unwrap().len() as u64, MAX_FILE_BYTES);
        assert_eq!(read_bytes(&dir).unwrap_err(), Error::Unreadable);
        assert_eq!(
            read_bytes(&dir.join("missing")).unwrap_err(),
            Error::Unreadable
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let dir = std::env::temp_dir().join(format!("whinchat-backup-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("pipe.json");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            return; // no mkfifo here
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let p = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_bytes(&p));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(5));
        if got.is_err() {
            // Let the blocked reader go, so that the test does not leave a thread behind.
            drop(std::fs::OpenOptions::new().write(true).open(&fifo));
        }
        assert_eq!(got.expect("it waited for a writer"), Err(Error::Unreadable));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_of_unknown_entries_lose_control_and_direction_characters() {
        let text = "{\"format\":\"whinchat-settings\",\"version\":1,\"a\\u202eb\\u2066c\\u200bd\\u0007e\":1}";
        let (_, info) = parse_with_info(text, None).unwrap();
        assert_eq!(info.unknown_names, ["file.abcde"]);
    }

    #[test]
    fn entries_this_program_does_not_know_are_counted_and_named() {
        let text = r#"{"format":"whinchat-settings","version":1,"extra":1,"other":{},
            "gui":{"theme":"dark","newPref":true,"alarm":{},"na\nme":1},
            "accounts":[{"backend":"corp","token":"x","label":"A"},{"backend":"corp","password":"y","server":"s.example.invalid"}]}"#;
        let (parsed, info) = parse_with_info(text, None).unwrap();
        assert_eq!(parsed.settings.theme, "dark");
        assert_eq!(info.version, 1);
        // extra, other, newPref, alarm (known but never imported), na\nme, token, password.
        assert_eq!(info.unknown, 7);
        // What an export never holds counts as ignored, like the alarm does.
        let text = r#"{"format":"whinchat-settings","version":1,
            "gui":{"focus":{},"comfort":{},"windows":{},"theme":"dark"}}"#;
        assert_eq!(parse_with_info(text, None).unwrap().1.unknown, 3);
        assert!(info.unknown_names.contains(&"file.extra".to_string()));
        assert!(info.unknown_names.contains(&"accounts.token".to_string()));
        assert!(
            info.unknown_names.contains(&"gui.name".to_string()),
            "control characters are dropped"
        );
        // The values of unknown entries are never read.
        assert_eq!(parsed.accounts.len(), 2);
        assert!(
            !format!("{parsed:?}").contains("\"x\"") && !format!("{parsed:?}").contains("password")
        );
        // The list of names is bounded.
        let many: String = (0..100).map(|i| format!(r#","k{i}":1"#)).collect();
        let big = format!(r#"{{"format":"whinchat-settings","version":1{many}}}"#);
        let (_, info) = parse_with_info(&big, None).unwrap();
        assert_eq!(
            (info.unknown, info.unknown_names.len()),
            (100, MAX_UNKNOWN_NAMES)
        );
    }

    #[test]
    fn older_versions_are_brought_up_step_by_step() {
        fn one(v: &mut Value) {
            let mut steps = v["steps"].as_array().cloned().unwrap_or_default();
            steps.push(json!("one"));
            v["steps"] = Value::Array(steps);
        }
        fn two(v: &mut Value) {
            let mut steps = v["steps"].as_array().cloned().unwrap_or_default();
            steps.push(json!("two"));
            v["steps"] = Value::Array(steps);
        }
        let run = |from: u64| {
            let mut v = json!({});
            migrate_with(&mut v, from, &[one, two]);
            v["steps"].clone()
        };
        assert_eq!(run(1), json!(["one", "two"]));
        assert_eq!(run(2), json!(["two"]));
        assert_eq!(run(3), Value::Null);
        assert_eq!(run(0), json!(["one", "two"]));
        assert_eq!(run(u64::MAX), Value::Null);
        // The table matches the version the program writes.
        assert_eq!(MIGRATIONS.len() as u64 + 1, VERSION);
    }

    #[test]
    fn sections_switch_whole_groups_of_the_preview_off() {
        let (cur_s, cur_st) = sample();
        let mut file_s = cur_s.clone();
        file_s.theme = "light".into();
        let file = Parsed {
            settings: file_s,
            areas: vec![Area {
                id: "n".into(),
                name: "New".into(),
            }],
            accounts: vec![FileAccount {
                source_ref: String::new(),
                meta: {
                    let mut m = account("x", "Newcomer");
                    m.backend = "talk".into();
                    m.server = Some("other.example.invalid".into());
                    m
                },
            }],
        };
        let plan_of = |s: Sections| {
            let chosen = select(&file, (&cur_s, &cur_st), s);
            plan((&cur_s, &cur_st), &chosen, &mut counter())
        };
        let all = plan_of(Sections::default());
        let [settings, areas, accounts] = all.per_group();
        assert!(settings > 0 && areas > 0 && accounts > 0);
        let only = |on: &str| {
            let mut s = Sections {
                settings: false,
                areas: false,
                accounts: false,
            };
            s.set(on, true);
            plan_of(s)
        };
        assert_eq!(only("settings").per_group(), [settings, 0, 0]);
        assert_eq!(only("accounts").per_group()[0..2], [0, 0]);
        // Without the areas, the areas that exist stay (and the accounts keep theirs).
        let no_areas = plan_of(Sections {
            areas: false,
            ..Sections::default()
        });
        assert_eq!(no_areas.store.areas, cur_st.areas);
        assert_eq!(no_areas.per_group()[1], 0);
        // Without the accounts the existing ones are untouched and no placeholder is made.
        // (With the areas on, an account of a removed area loses it, as in any import.)
        let no_accounts = plan_of(Sections {
            accounts: false,
            areas: false,
            ..Sections::default()
        });
        assert_eq!(no_accounts.store.accounts, cur_st.accounts);
        assert_eq!(no_accounts.per_group()[2], 0);
        // Nothing on means nothing to do.
        let none = plan_of(Sections {
            settings: false,
            areas: false,
            accounts: false,
        });
        assert!(none.items.is_empty());
        assert_eq!(none.settings, cur_s);
        assert_eq!(none.store, cur_st);
        let mut s = Sections::default();
        assert!(!s.set("nonsense", false) && s.any());
    }

    #[test]
    fn the_view_tells_the_file_and_the_sections() {
        let (s, st) = sample();
        let (parsed, mut info) = parse_with_info(&export(&s, &st), None).unwrap();
        info.encrypted = true;
        let plan = plan((&s, &st), &parsed, &mut counter());
        let extra = Extra {
            info: &info,
            sections: Sections {
                areas: false,
                ..Sections::default()
            },
            available: plan.per_group(),
        };
        let v: Value = serde_json::from_str(&view_json_with(
            "preview",
            None,
            "f.age",
            Some(&plan),
            false,
            Some(&extra),
        ))
        .unwrap();
        assert_eq!(v["facts"]["encrypted"], true);
        assert_eq!(
            v["facts"]["sections"][1],
            json!({"name": "areas", "on": false, "changes": 0})
        );
        let plain: Value = serde_json::from_str(&view_json("idle", None, "", None, false)).unwrap();
        assert_eq!(plain["facts"], Value::Null);
        // Every new error has a key the interface knows.
        for e in [
            Error::NeedPassphrase,
            Error::WrongPassphrase,
            Error::WeakPassphrase,
            Error::AgeFormat,
            Error::WorkFactor,
            Error::Corrupt,
            Error::Resources,
            Error::NothingSelected,
        ] {
            assert!(!e.key().is_empty() && !e.key().contains(' '));
        }
    }
}
