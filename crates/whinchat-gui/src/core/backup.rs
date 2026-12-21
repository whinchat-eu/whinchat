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
//! An import is two steps: [`plan`] works out what would change (and shows
//! it), applying it is the caller's business, in one step, after the person
//! agreed. The previous state is kept as a [`Backup`] for one undo.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use super::settings::Settings;
use super::store::{self, AccountMeta, Area, StoreData};

pub const FORMAT: &str = "whinchat-settings";
pub const VERSION: u64 = 1;
/// The most an import reads.
pub const MAX_BYTES: u64 = 256 * 1024;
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
    }
    let v = json!({
        "format": FORMAT, "version": VERSION,
        "gui": gui,
        "areas": store.areas.iter().map(|a| json!({"id": a.id, "name": a.name})).collect::<Vec<_>>(),
        "accounts": accounts,
    });
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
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

/// Reads at most [`MAX_BYTES`] of a file.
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

/// Tolerant: unknown keys are ignored, a broken item is skipped, a wrong
/// value falls back to its default. Strict about identity: the format name
/// and the version.
pub fn parse(text: &str, lang: Option<&str>) -> Result<Parsed, Error> {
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
    Ok(Parsed {
        settings,
        areas,
        accounts,
    })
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
    let file_settings = Settings {
        alarm: cur_settings.alarm.clone(),
        focus: cur_settings.focus.clone(),
        comfort: cur_settings.comfort.clone(),
        windows: cur_settings.windows.clone(),
        ..file.settings.clone()
    };
    let (old, new) = (cur_settings.to_value(), file_settings.to_value());
    if let (Some(o), Some(n)) = (old.as_object(), new.as_object()) {
        for (k, nv) in n {
            let ov = o.get(k).unwrap_or(&Value::Null);
            if ov != nv {
                items.push(Item {
                    group: "settings",
                    name: kebab(k),
                    change: Change::Changed,
                    from: shown(ov),
                    to: shown(nv),
                    fields: String::new(),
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
    json!({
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
        assert_eq!(parsed.settings, s);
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
}
