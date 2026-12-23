//! What the person chose for the local AI features, kept in `ai.json` next to the other settings.
//! Everything is off until they switch it on; a missing, damaged or hostile file is the default
//! (all off, no address). The file holds no text of messages, no token and no model data.
//!
//! FUZZ: entry point `parse` (`ai_settings`).

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::registry::language_code;

/// The most bytes of the file that are read. The other limits allow a file of about 507 KiB
/// (500 keys of 512 escaped bytes), and a file that is saved must read back: a larger one would
/// lose every setting.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// The most conversations with "translate incoming messages" on.
pub const MAX_AUTO: usize = 500;
const MAX_KEY: usize = 512;
const MAX_URL: usize = 512;
const MAX_MODEL: usize = 128;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// The master switch of the translation (off).
    pub translation_enabled: bool,
    /// The language to translate into (`""`: the language of the interface).
    pub target: String,
    /// Conversations (`account|conversation`) whose incoming messages are translated.
    pub auto: BTreeSet<String>,
    /// The master switch of the summary (off).
    pub summary_enabled: bool,
    /// The address of the model server (empty: none).
    pub summary_url: String,
    /// The person confirmed that the server is another machine of their network.
    pub summary_allow_lan: bool,
    /// The model name some servers (Ollama) want in the request.
    pub summary_model: String,
    /// A bearer token for the server is in the secret store (the token itself is not here).
    pub summary_token_set: bool,
}

/// Reads the file; anything that does not read is the default.
pub fn parse(bytes: &[u8]) -> Settings {
    if bytes.len() > MAX_FILE_BYTES {
        return Settings::default();
    }
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Settings::default();
    };
    let flag = |o: &Value, k: &str| o.get(k).and_then(Value::as_bool) == Some(true);
    // The limits count characters: the interface cuts what it saves at characters, and what it
    // saves must read back.
    let text = |o: &Value, k: &str, max: usize| {
        o.get(k)
            .and_then(Value::as_str)
            .filter(|s| s.chars().count() <= max && !s.chars().any(char::is_control))
            .map_or_default(str::to_string)
    };
    let (tr, su) = (v.get("translation"), v.get("summary"));
    let null = Value::Null;
    let (tr, su) = (tr.unwrap_or(&null), su.unwrap_or(&null));
    let target = text(tr, "target", 8);
    Settings {
        translation_enabled: flag(tr, "enabled"),
        target: if language_code(&target) {
            target
        } else {
            String::new()
        },
        auto: tr
            .get("auto")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|k| auto_key(k))
            .take(MAX_AUTO)
            .map(str::to_string)
            .collect(),
        summary_enabled: flag(su, "enabled"),
        summary_url: text(su, "url", MAX_URL),
        summary_allow_lan: flag(su, "allowLan"),
        summary_model: text(su, "model", MAX_MODEL),
        summary_token_set: flag(su, "tokenSet"),
    }
}

/// Whether `key` may be in the list of auto-translated conversations. The interface asks before
/// it saves one: a key that `parse` drops would be lost at the next start.
pub fn auto_key(key: &str) -> bool {
    key.len() <= MAX_KEY && key.contains('|') && !key.chars().any(char::is_control)
}

impl Settings {
    pub fn to_json(&self) -> String {
        let v = json!({
            "version": 1,
            "translation": {
                "enabled": self.translation_enabled,
                "target": self.target,
                "auto": self.auto,
            },
            "summary": {
                "enabled": self.summary_enabled,
                "url": self.summary_url,
                "allowLan": self.summary_allow_lan,
                "model": self.summary_model,
                "tokenSet": self.summary_token_set,
            },
        });
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_off_by_default() {
        let s = Settings::default();
        assert!(!s.translation_enabled && !s.summary_enabled && !s.summary_allow_lan);
        assert!(s.summary_url.is_empty() && s.auto.is_empty());
        for bad in [
            &b""[..],
            b"{}",
            b"[]",
            b"null",
            b"\xff\xfe",
            b"{\"translation\":5}",
        ] {
            assert_eq!(parse(bad), s);
        }
        assert_eq!(parse(&vec![b' '; MAX_FILE_BYTES + 1]), s);
    }

    #[test]
    fn a_file_round_trips_and_hostile_values_are_dropped() {
        let s = Settings {
            translation_enabled: true,
            target: "de".into(),
            auto: ["acct|conv-1".to_string()].into(),
            summary_enabled: true,
            summary_url: "http://127.0.0.1:8080".into(),
            summary_allow_lan: true,
            summary_model: "tiny".into(),
            summary_token_set: true,
        };
        assert_eq!(parse(s.to_json().as_bytes()), s);
        let hostile = br#"{"translation":{"enabled":"yes","target":"../x","auto":["no-separator","a|b\u0000c",5,"ok|1"]},
            "summary":{"enabled":1,"url":"http://x\n","allowLan":"true","model":7}}"#;
        let p = parse(hostile);
        assert!(!p.translation_enabled && !p.summary_enabled && !p.summary_allow_lan);
        assert_eq!(p.target, "");
        assert_eq!(p.auto, ["ok|1".to_string()].into());
        assert_eq!((p.summary_url.as_str(), p.summary_model.as_str()), ("", ""));
        let many = format!(
            "{{\"translation\":{{\"auto\":[{}]}}}}",
            (0..MAX_AUTO + 50)
                .map(|i| format!("\"a|{i}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(parse(many.as_bytes()).auto.len(), MAX_AUTO);
    }

    #[test]
    fn names_with_umlauts_at_the_limit_read_back() {
        // The interface keeps up to 128 and 512 characters; with umlauts that is more bytes.
        let s = Settings {
            summary_url: format!("http://{}", "\u{fc}".repeat(MAX_URL - 7)),
            summary_model: "\u{e4}".repeat(MAX_MODEL),
            ..Settings::default()
        };
        assert!(s.summary_url.len() > MAX_URL && s.summary_model.len() > MAX_MODEL);
        assert_eq!(parse(s.to_json().as_bytes()), s);
        let over = Settings {
            summary_model: "\u{e4}".repeat(MAX_MODEL + 1),
            ..Settings::default()
        };
        assert_eq!(parse(over.to_json().as_bytes()).summary_model, "");
    }

    #[test]
    fn the_largest_file_the_limits_allow_reads_back() {
        // Every field at its limit in the characters that take the most room in the file: keys of
        // `"` and `\` (two bytes each once escaped), texts of four-byte characters.
        let s = Settings {
            translation_enabled: true,
            target: "zzz-Zzzz".into(),
            auto: (0..MAX_AUTO)
                .map(|i| {
                    let bits: String = (0..9)
                        .map(|b| if i >> b & 1 == 1 { '\\' } else { '"' })
                        .collect();
                    format!("|{bits}{}", "\"".repeat(MAX_KEY - 10))
                })
                .collect(),
            summary_enabled: true,
            summary_url: "\u{1f600}".repeat(MAX_URL),
            summary_allow_lan: true,
            summary_model: "\u{1f600}".repeat(MAX_MODEL),
            summary_token_set: true,
        };
        assert_eq!(s.auto.len(), MAX_AUTO);
        assert!(s.auto.iter().all(|k| k.len() == MAX_KEY && auto_key(k)));
        let file = s.to_json();
        assert!(file.len() <= MAX_FILE_BYTES, "{}", file.len());
        assert_eq!(parse(file.as_bytes()), s);
    }
}
