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
const MAX_FILE: u64 = 256 * 1024;

/// A user-defined group of accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub id: String,
    pub name: String,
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

/// 1 to 3 characters, upper case.
pub fn clean_abbr(s: &str) -> Option<String> {
    clean_text(s, MAX_ABBR).map(|t| t.to_uppercase())
}

fn clean_feature(s: &str) -> Option<String> {
    (s.len() <= MAX_FEATURE_LEN
        && !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
    .then(|| s.to_string())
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
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "backend": self.backend, "profile": self.profile,
            "server": self.server, "label": self.label, "color": self.color, "abbr": self.abbr,
            "area": self.area, "allowUnprotected": self.allow_unprotected,
            "readReceipts": self.read_receipts, "typingIndicator": self.typing_indicator,
            "disabledFeatures": self.disabled_features,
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
            "version": 1,
            "areas": self.areas.iter().map(|a| json!({"id": a.id, "name": a.name})).collect::<Vec<_>>(),
            "accounts": self.accounts.iter().map(AccountMeta::to_json).collect::<Vec<_>>(),
        });
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }

    /// Tolerant: anything that does not parse is skipped.
    pub fn from_json_str(text: &str) -> Self {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Self::default();
        };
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
        std::fs::write(&path, vec![b' '; 300 * 1024]).unwrap();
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
