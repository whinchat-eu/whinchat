//! GUI texts with Fluent. The core's own texts (`core.ftl`: errors, presence
//! names) and the QML texts (`gui.ftl`) are loaded together per language.

use whinchat_protocol::i18n::{FluentArgs, Localizer};

const SOURCES: &[(&str, &str)] = &[
    ("en", include_str!("../../locales/en/core.ftl")),
    ("en", include_str!("../../locales/en/gui.ftl")),
    ("de", include_str!("../../locales/de/core.ftl")),
    ("de", include_str!("../../locales/de/gui.ftl")),
];

pub fn localizer(language: &str) -> Localizer {
    Localizer::with_sources(language, SOURCES)
}

/// The text of `key`; `args_json` is an object such as `{"n": 3}`. A missing
/// key gives the key itself, broken arguments are ignored.
pub fn translate(loc: &Localizer, key: &str, args_json: Option<&str>) -> String {
    let args = args_json
        .filter(|a| !a.trim().is_empty())
        .and_then(|a| serde_json::from_str::<serde_json::Value>(a).ok())
        .and_then(|v| match v {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        });
    let Some(map) = args else {
        return loc.tr(key);
    };
    let mut fluent = FluentArgs::new();
    for (name, value) in map {
        match value {
            serde_json::Value::String(s) => fluent.set(name, s),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => fluent.set(name, i),
                None => fluent.set(name, n.as_f64().unwrap_or_default()),
            },
            serde_json::Value::Bool(b) => fluent.set(name, b.to_string()),
            _ => {}
        }
    }
    loc.tr_args(key, &fluent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_load_and_answer() {
        let en = localizer("en");
        let de = localizer("de");
        assert_eq!(de.language(), "de");
        assert_eq!(translate(&en, "presence-dnd", None), "Do not disturb");
        assert_eq!(translate(&de, "presence-dnd", None), "Nicht stören");
    }

    #[test]
    fn every_error_and_presence_key_exists_in_both_languages() {
        let keys = [
            "generic",
            "not-signed-in",
            "session-expired",
            "sign-in-declined",
            "sign-in-expired",
            "sign-in-blocked",
            "network",
            "rate-limited",
            "not-found",
            "permission-denied",
            "invalid-input",
            "insecure-connection",
            "account-exists",
            "unsupported",
        ]
        .map(|k| format!("error-{k}"))
        .into_iter()
        .chain(
            [
                "available",
                "busy",
                "dnd",
                "away",
                "brb",
                "offline",
                "unknown",
            ]
            .map(|k| format!("presence-{k}")),
        );
        let (en, de) = (localizer("en"), localizer("de"));
        for k in keys {
            assert!(en.lookup(&k, None).is_some(), "en {k}");
            assert!(de.lookup(&k, None).is_some(), "de {k}");
            if k != "presence-offline" {
                assert_ne!(en.tr(&k), de.tr(&k), "{k} is translated");
            }
        }
    }

    #[test]
    fn german_texts_use_du() {
        let de = localizer("de");
        for k in [
            "error-session-expired",
            "error-network",
            "error-permission-denied",
        ] {
            let t = de.tr(k);
            assert!(!t.contains("Sie ") && !t.contains("Ihre"), "{t}");
        }
    }

    #[test]
    fn missing_key_gives_the_key_and_unknown_language_english() {
        assert_eq!(
            translate(&localizer("de"), "no-such-key", None),
            "no-such-key"
        );
        assert_eq!(translate(&localizer("xx"), "presence-away", None), "Away");
    }

    #[test]
    fn arguments_come_from_json() {
        let loc = Localizer::with_sources(
            "de",
            &[
                (
                    "en",
                    "unread = { $n ->\n [one] { $n } new\n *[other] { $n } new ones\n }\nhello = Hi { $name }\n",
                ),
                ("de", "hello = Hallo { $name }\n"),
            ],
        );
        assert_eq!(
            translate(&loc, "hello", Some(r#"{"name":"Demo"}"#)),
            "Hallo Demo"
        );
        assert_eq!(translate(&loc, "unread", Some(r#"{"n":1}"#)), "1 new");
        assert_eq!(translate(&loc, "unread", Some(r#"{"n":3}"#)), "3 new ones");
        // Broken or non-object arguments fall back to the plain lookup.
        assert_eq!(translate(&loc, "hello", Some("[1")), "Hallo {$name}");
        assert_eq!(translate(&loc, "hello", Some("[1]")), "Hallo {$name}");
        assert_eq!(translate(&loc, "hello", Some("")), "Hallo {$name}");
    }
}
