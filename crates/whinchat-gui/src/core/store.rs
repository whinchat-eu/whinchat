//! The account store: what Whinchat knows about its accounts besides the
//! backends' own sign-ins. JSON, private, written atomically, no secrets and
//! no tokens. Reading is tolerant: a broken entry is skipped, never fatal.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Value, json};

use super::fsutil;

pub const MAX_ACCOUNTS: usize = 64;
pub const MAX_AREAS: usize = 32;
pub const MAX_LABEL: usize = 64;
pub const MAX_AREA_NAME: usize = 48;
pub const MAX_ABBR: usize = 3;
pub const MAX_FEATURES: usize = 64;
const MAX_FEATURE_LEN: usize = 64;
/// Above what `save` writes with every count and text at its bound (about 750 KiB), so a
/// file of ours is never too big for its reader.
pub(crate) const MAX_FILE: u64 = 1024 * 1024;
/// The version of the store file. 1: accounts and areas. 2: adds the status
/// sync switches (`syncOut`, `syncIn`) and `placeholder`. 3: adds the calendar
/// mirroring settings (`calendarPairs`). Older files load with the new values
/// off (see [`migrate`]); the next write is version 3.
pub const VERSION: u64 = 3;
/// The most calendar pairs one account holds.
pub const MAX_CALENDAR_PAIRS: usize = 16;

/// A user-defined group of accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub id: String,
    pub name: String,
}

/// The calendar mirroring of one ordered pair of accounts: events of the
/// account that holds the setting (A) become details-free "Busy" blocks in
/// `target` (B). Everything is off until the person switches it on, and the
/// settings export never carries it (see `core::calendar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarPair {
    /// The account id the blocks go to.
    pub target: String,
    /// Mirror on request ("mirror now"). Default off.
    pub busy_block: bool,
    /// Keep the blocks in step by itself (create, move, delete). Needs
    /// `busy_block`. Default off.
    pub realtime: bool,
    /// Also mirror tentative events (default off) ...
    pub include_tentative: bool,
    /// ... and all-day events (default on).
    pub include_all_day: bool,
}

impl CalendarPair {
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            busy_block: false,
            realtime: false,
            include_tentative: false,
            include_all_day: true,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "target": self.target, "busyBlock": self.busy_block, "realtime": self.realtime,
            "includeTentative": self.include_tentative, "includeAllDay": self.include_all_day,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let target = v.get("target")?.as_str()?;
        if target.is_empty() || target.len() > 130 || target.chars().any(char::is_control) {
            return None;
        }
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let busy_block = flag("busyBlock", false);
        Some(Self {
            target: target.to_string(),
            busy_block,
            // Real time needs the mirroring itself.
            realtime: busy_block && flag("realtime", false),
            include_tentative: flag("includeTentative", false),
            include_all_day: flag("includeAllDay", true),
        })
    }
}

/// What Whinchat stores per account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMeta {
    /// The id the UI sees: `<backend>:<profile>`.
    pub id: String,
    pub backend: String,
    /// Names the backend instance's storage; generated, never user input.
    /// Empty for a sign-in from before the interface had accounts: the
    /// backend's first one.
    pub profile: String,
    /// The server of a backend that asks for one. Part of the account's
    /// identity: the same user name on two servers is two accounts.
    pub server: Option<String>,
    /// The person's name for the account; empty until suggested.
    pub label: String,
    /// `#rrggbb`; empty until suggested.
    pub color: String,
    /// 1 to 3 characters; empty until suggested.
    pub abbr: String,
    pub area: Option<String>,
    pub allow_unprotected: bool,
    pub read_receipts: bool,
    pub typing_indicator: bool,
    /// Optional features the person switched off, by feature key.
    pub disabled_features: BTreeSet<String>,
    /// Share the status the person sets here with the other accounts that
    /// follow (default off).
    pub sync_out: bool,
    /// Follow the status the person sets on another account that shares it
    /// (default off).
    pub sync_in: bool,
    /// Created by an import of settings: signed out, waits for a sign-in. No
    /// backend instance exists for it and none is started.
    pub placeholder: bool,
    /// Calendar mirroring from this account to others, one entry per target.
    pub calendar_pairs: Vec<CalendarPair>,
    /// The person may create, change and delete appointments of this account from
    /// the calendar view, each after a confirmation. Default off; never exported.
    pub calendar_edit: bool,
    /// Calls of this account accept candidates of the other side in a private network (a
    /// peer on the same network). Default off; never exported.
    pub calls_private_peers: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreData {
    pub areas: Vec<Area>,
    pub accounts: Vec<AccountMeta>,
}

/// Random lower-case hex of `len` characters (at most 32), for generated names.
/// Not for secrets: names only have to differ.
pub fn random_hex(len: usize) -> String {
    use std::hash::{BuildHasher, Hasher};
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut out = String::new();
    for round in 0u8..2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(time);
        h.write_u8(round);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.truncate(len.min(32));
    out
}

pub fn account_id(backend: &str, profile: &str) -> String {
    format!("{backend}:{profile}")
}

/// Letters, digits, `_` and `-`, 1 to 64 characters: safe as a file name.
pub fn valid_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A profile name: [`valid_name`], or empty for the first account of a
/// backend (an existing sign-in from before the interface had accounts).
pub fn valid_profile(s: &str) -> bool {
    s.is_empty() || valid_name(s)
}

/// `#rrggbb` in lower case, or `None`.
pub fn clean_color(s: &str) -> Option<String> {
    let s = s.trim();
    let hex = s.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

fn clean_text(s: &str, max: usize) -> Option<String> {
    let s = s.trim();
    let n = s.chars().count();
    (n >= 1 && n <= max && !s.chars().any(char::is_control)).then(|| s.to_string())
}

pub fn clean_label(s: &str) -> Option<String> {
    clean_text(s, MAX_LABEL)
}

pub fn clean_area_name(s: &str) -> Option<String> {
    clean_text(s, MAX_AREA_NAME)
}

/// A server address as typed: trimmed, 1 to 253 characters, no control characters.
pub fn clean_server(s: &str) -> Option<String> {
    clean_text(s, 253)
}

/// 1 to 3 characters, upper case (counted after the case change: "ß" becomes "SS").
pub fn clean_abbr(s: &str) -> Option<String> {
    clean_text(&s.to_uppercase(), MAX_ABBR)
}

fn clean_feature(s: &str) -> Option<String> {
    (s.len() <= MAX_FEATURE_LEN
        && !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
    .then(|| s.to_string())
}

/// Brings a store of an older version to the current one, step by step. Every
/// step only adds what the next version reads, with the careful default; a
/// file from a newer version is read as far as it is understood.
fn migrate(v: &mut Value) {
    let version = v.get("version").and_then(Value::as_u64).unwrap_or(1);
    if version < 2
        && let Some(accounts) = v.get_mut("accounts").and_then(Value::as_array_mut)
    {
        // 1 -> 2: nobody shares or follows a status until the person says so,
        // and a stored account is a real one.
        for a in accounts.iter_mut().filter_map(Value::as_object_mut) {
            a.entry("syncOut").or_insert(json!(false));
            a.entry("syncIn").or_insert(json!(false));
            a.entry("placeholder").or_insert(json!(false));
        }
    }
    // 2 -> 3: no calendar mirroring until the person sets it up (an absent
    // `calendarPairs` reads as none).
}

impl AccountMeta {
    /// The two may be on the same server: they are not when both servers are
    /// known and differ (host names do not differ by case).
    pub fn maybe_same_server(&self, other: &Self) -> bool {
        match (&self.server, &other.server) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        }
    }

    pub fn new(backend: &str, profile: &str) -> Self {
        Self {
            id: account_id(backend, profile),
            backend: backend.to_string(),
            profile: profile.to_string(),
            server: None,
            label: String::new(),
            color: String::new(),
            abbr: String::new(),
            area: None,
            allow_unprotected: false,
            read_receipts: true,
            typing_indicator: true,
            disabled_features: BTreeSet::new(),
            sync_out: false,
            sync_in: false,
            placeholder: false,
            calendar_pairs: Vec::new(),
            calendar_edit: false,
            calls_private_peers: false,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "backend": self.backend, "profile": self.profile,
            "server": self.server, "label": self.label, "color": self.color, "abbr": self.abbr,
            "area": self.area, "allowUnprotected": self.allow_unprotected,
            "readReceipts": self.read_receipts, "typingIndicator": self.typing_indicator,
            "disabledFeatures": self.disabled_features,
            "syncOut": self.sync_out, "syncIn": self.sync_in, "placeholder": self.placeholder,
            "calendarPairs": self.calendar_pairs.iter().map(CalendarPair::to_json).collect::<Vec<_>>(),
            "calendarEdit": self.calendar_edit,
            "callsPrivatePeers": self.calls_private_peers,
        })
    }

    fn from_json(v: &Value, areas: &[Area]) -> Option<Self> {
        let backend = v.get("backend")?.as_str()?;
        let profile = v.get("profile")?.as_str()?;
        if !valid_name(backend) || !valid_profile(profile) {
            return None;
        }
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let mut m = Self::new(backend, profile);
        m.server = text("server").and_then(clean_server);
        m.label = text("label").and_then(clean_label).unwrap_or_default();
        m.color = text("color").and_then(clean_color).unwrap_or_default();
        m.abbr = text("abbr").and_then(clean_abbr).unwrap_or_default();
        m.area = text("area")
            .filter(|a| areas.iter().any(|x| x.id == *a))
            .map(str::to_string);
        m.allow_unprotected = flag("allowUnprotected", false);
        m.read_receipts = flag("readReceipts", true);
        m.typing_indicator = flag("typingIndicator", true);
        m.sync_out = flag("syncOut", false);
        m.sync_in = flag("syncIn", false);
        m.placeholder = flag("placeholder", false);
        m.calendar_edit = flag("calendarEdit", false);
        m.calls_private_peers = flag("callsPrivatePeers", false);
        for p in v
            .get("calendarPairs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(CalendarPair::from_json)
        {
            if m.calendar_pairs.len() < MAX_CALENDAR_PAIRS
                && m.calendar_pairs.iter().all(|x| x.target != p.target)
            {
                m.calendar_pairs.push(p);
            }
        }
        m.disabled_features = v
            .get("disabledFeatures")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().and_then(clean_feature))
            .take(MAX_FEATURES)
            .collect();
        Some(m)
    }
}

impl StoreData {
    pub fn to_json_string(&self) -> String {
        let v = json!({
            "version": VERSION,
            "areas": self.areas.iter().map(|a| json!({"id": a.id, "name": a.name})).collect::<Vec<_>>(),
            "accounts": self.accounts.iter().map(AccountMeta::to_json).collect::<Vec<_>>(),
        });
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }

    /// Tolerant: anything that does not parse is skipped.
    pub fn from_json_str(text: &str) -> Self {
        let Ok(mut v) = serde_json::from_str::<Value>(text) else {
            return Self::default();
        };
        migrate(&mut v);
        let mut data = Self::default();
        for a in v
            .get("areas")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = a
                .get("id")
                .and_then(Value::as_str)
                .filter(|i| valid_name(i));
            let name = a
                .get("name")
                .and_then(Value::as_str)
                .and_then(clean_area_name);
            if let (Some(id), Some(name)) = (id, name)
                && data.areas.len() < MAX_AREAS
                && data.areas.iter().all(|x| x.id != id)
            {
                data.areas.push(Area {
                    id: id.to_string(),
                    name,
                });
            }
        }
        for a in v
            .get("accounts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(m) = AccountMeta::from_json(a, &data.areas)
                && data.accounts.len() < MAX_ACCOUNTS
                && data.accounts.iter().all(|x| x.id != m.id)
            {
                data.accounts.push(m);
            }
        }
        data
    }

    /// A missing, too big or broken file gives an empty store.
    pub fn load(path: &Path) -> Self {
        fsutil::read_bounded(path, MAX_FILE).map_or_else(Self::default, |t| Self::from_json_str(&t))
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        fsutil::write_private_atomic(path, self.to_json_string().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    fn sample() -> StoreData {
        let mut a = AccountMeta::new("corp", "acct-1");
        a.label = "Work account".into();
        a.server = Some("chat.example.invalid".into());
        a.color = "#2563eb".into();
        a.abbr = "WA".into();
        a.area = Some("area-1".into());
        a.allow_unprotected = true;
        a.read_receipts = false;
        a.disabled_features.insert("gifs".into());
        StoreData {
            areas: vec![Area {
                id: "area-1".into(),
                name: "Work".into(),
            }],
            accounts: vec![a, AccountMeta::new("corp", "acct-2")],
        }
    }

    #[test]
    fn save_then_load_round_trips_and_the_file_is_private() {
        let dir = temp_dir("store-roundtrip");
        let path = dir.join("gui-accounts.json");
        sample().save(&path).unwrap();
        assert_eq!(StoreData::load(&path), sample());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn missing_big_or_broken_files_give_an_empty_store() {
        let dir = temp_dir("store-broken");
        let path = dir.join("gui-accounts.json");
        assert_eq!(StoreData::load(&path), StoreData::default());
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(StoreData::load(&path), StoreData::default());
        std::fs::write(&path, vec![b' '; 1100 * 1024]).unwrap();
        assert_eq!(StoreData::load(&path), StoreData::default());
    }

    #[test]
    fn broken_entries_are_skipped_and_values_are_repaired() {
        let text = r##"{
          "areas": [{"id":"a1","name":"Work"}, {"id":"../x","name":"Bad"}, {"id":"a1","name":"Twice"}, {"name":"No id"}],
          "accounts": [
            {"backend":"corp","profile":"p1","label":"  Mine  ","color":"#ABCDEF","abbr":"ab","area":"a1"},
            {"backend":"corp","profile":"../etc"},
            {"backend":"corp","profile":"p1"},
            {"backend":"corp","profile":"p2","color":"red","abbr":"toolong","label":"","area":"gone",
             "disabledFeatures":["gifs","Bad Key",5]},
            "junk"
          ]}"##;
        let d = StoreData::from_json_str(text);
        assert_eq!(d.areas.len(), 1);
        assert_eq!(d.accounts.len(), 2);
        let a = &d.accounts[0];
        assert_eq!(
            (
                a.label.as_str(),
                a.color.as_str(),
                a.abbr.as_str(),
                a.area.as_deref()
            ),
            ("Mine", "#abcdef", "AB", Some("a1"))
        );
        let b = &d.accounts[1];
        assert_eq!(
            (b.label.as_str(), b.color.as_str(), b.abbr.as_str()),
            ("", "", "")
        );
        assert_eq!(b.area, None);
        assert_eq!(b.disabled_features, BTreeSet::from(["gifs".to_string()]));
        assert!(b.read_receipts && b.typing_indicator && !b.allow_unprotected);
    }

    #[test]
    fn a_version_1_store_loads_with_the_new_switches_off_and_is_written_as_the_current_version() {
        let v1 = r#"{"version":1,"areas":[],"accounts":[
            {"backend":"corp","profile":"p1","label":"Mine","readReceipts":false}]}"#;
        let d = StoreData::from_json_str(v1);
        let a = &d.accounts[0];
        assert!(!a.sync_out && !a.sync_in && !a.placeholder);
        assert!(!a.read_receipts, "what was stored stays");
        let text = d.to_json_string();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], VERSION);
        assert_eq!(v["accounts"][0]["syncOut"], false);
        // Round trip of the new values.
        let mut d = sample();
        d.accounts[0].sync_out = true;
        d.accounts[1].sync_in = true;
        d.accounts[1].placeholder = true;
        assert_eq!(StoreData::from_json_str(&d.to_json_string()), d);
        // Wrong types fall back to the careful default.
        let bad = r#"{"accounts":[{"backend":"corp","profile":"p","syncOut":"yes","syncIn":1}]}"#;
        let a = &StoreData::from_json_str(bad).accounts[0];
        assert!(!a.sync_out && !a.sync_in);
    }

    #[test]
    fn calendar_pairs_default_off_round_trip_and_are_repaired() {
        // An older file has none; the new store has the careful defaults.
        let old = r#"{"version":2,"accounts":[{"backend":"corp","profile":"p1"}]}"#;
        assert!(
            StoreData::from_json_str(old).accounts[0]
                .calendar_pairs
                .is_empty()
        );
        let p = CalendarPair::new("talk:p2");
        assert!(!p.busy_block && !p.realtime && !p.include_tentative && p.include_all_day);
        // Round trip.
        let mut d = sample();
        d.accounts[0].calendar_pairs = vec![
            CalendarPair {
                busy_block: true,
                realtime: true,
                include_tentative: true,
                include_all_day: false,
                ..CalendarPair::new("talk:p2")
            },
            CalendarPair::new("corp:acct-2"),
        ];
        assert_eq!(StoreData::from_json_str(&d.to_json_string()), d);
        // Wrong types fall back to off; real time without mirroring is off; doubles and junk go.
        let bad = r#"{"accounts":[{"backend":"corp","profile":"p","calendarPairs":[
            {"target":"a","busyBlock":"yes","realtime":true},
            {"target":"b","realtime":true},
            {"target":"c","busyBlock":true,"realtime":1},
            {"target":"a","busyBlock":true},
            {"target":""}, {"busyBlock":true}, 5, "x"]}]}"#;
        let pairs = &StoreData::from_json_str(bad).accounts[0].calendar_pairs;
        let got: Vec<_> = pairs
            .iter()
            .map(|p| (p.target.as_str(), p.busy_block, p.realtime))
            .collect();
        assert_eq!(
            got,
            [("a", false, false), ("b", false, false), ("c", true, false)]
        );
        // Bounded.
        let many: Vec<Value> = (0..40)
            .map(|i| json!({"target": format!("t{i}")}))
            .collect();
        let text =
            json!({"accounts":[{"backend":"corp","profile":"p","calendarPairs":many}]}).to_string();
        assert_eq!(
            StoreData::from_json_str(&text).accounts[0]
                .calendar_pairs
                .len(),
            MAX_CALENDAR_PAIRS
        );
    }

    #[test]
    fn counts_are_bounded() {
        let accounts: Vec<Value> = (0..100)
            .map(|i| json!({"backend": "corp", "profile": format!("p{i}")}))
            .collect();
        let areas: Vec<Value> = (0..50)
            .map(|i| json!({"id": format!("a{i}"), "name": "x"}))
            .collect();
        let d =
            StoreData::from_json_str(&json!({"accounts": accounts, "areas": areas}).to_string());
        assert_eq!((d.accounts.len(), d.areas.len()), (MAX_ACCOUNTS, MAX_AREAS));
    }

    /// Everything at its bound (wide characters where text is free): `save` writes it and
    /// `load` reads it back whole. A file over `MAX_FILE` would be moved aside at the next
    /// start (`profilecheck::set_aside_unreadable`), every account's labels and areas with it.
    #[test]
    fn the_largest_store_that_save_writes_is_read_back_whole() {
        let wide = |n: usize| "\u{1F600}".repeat(n);
        let areas: Vec<Area> = (0..MAX_AREAS)
            .map(|i| Area {
                id: format!("{i:0>64}"),
                name: wide(MAX_AREA_NAME),
            })
            .collect();
        let accounts: Vec<AccountMeta> = (0..MAX_ACCOUNTS)
            .map(|i| {
                let mut a = AccountMeta::new(&"b".repeat(64), &format!("{i:0>64}"));
                a.server = Some(wide(253));
                a.label = wide(MAX_LABEL);
                a.color = "#2563eb".into();
                a.abbr = wide(MAX_ABBR);
                a.area = Some(areas[i % MAX_AREAS].id.clone());
                a.disabled_features = (0..MAX_FEATURES)
                    .map(|f| format!("{f:0>MAX_FEATURE_LEN$}"))
                    .collect();
                a.calendar_pairs = (0..MAX_CALENDAR_PAIRS)
                    .map(|p| CalendarPair::new(&format!("{p:0>130}")))
                    .collect();
                a
            })
            .collect();
        let data = StoreData { areas, accounts };
        let dir = temp_dir("store-largest");
        let path = dir.join("gui-accounts.json");
        data.save(&path).unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size <= MAX_FILE, "{size} bytes over the bound {MAX_FILE}");
        assert_eq!(StoreData::load(&path), data);
    }

    #[test]
    fn generated_names_are_valid_and_differ() {
        let (a, b) = (random_hex(12), random_hex(12));
        assert_eq!((a.len(), b.len()), (12, 12));
        assert_ne!(a, b);
        assert!(valid_name(&format!("acct-{a}")));
    }

    #[test]
    fn cleaners_check_length_and_characters() {
        assert_eq!(clean_color(" #00FF7f "), Some("#00ff7f".into()));
        assert_eq!(clean_color("#fff"), None);
        assert_eq!(clean_color("00ff7f"), None);
        assert_eq!(clean_abbr("ä1"), Some("Ä1".into()));
        assert_eq!(clean_abbr("abcd"), None);
        // What is stored reads back: the length counts after the case change.
        assert_eq!(clean_abbr("ßß"), None);
        assert_eq!(clean_abbr("ß"), Some("SS".into()));
        assert_eq!(clean_abbr("  "), None);
        assert_eq!(clean_label("a\nb"), None);
        assert_eq!(clean_label(&"x".repeat(65)), None);
        assert_eq!(clean_label(&"x".repeat(64)).map(|s| s.len()), Some(64));
        assert!(
            valid_name("acct-1a2b_3")
                && !valid_name("a/b")
                && !valid_name("")
                && !valid_name("a b")
                && valid_profile("")
                && !valid_profile("a/b")
        );
    }
}
