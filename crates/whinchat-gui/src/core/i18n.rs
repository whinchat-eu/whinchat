//! GUI texts with Fluent. The core's own texts (`core.ftl`: errors, presence
//! names) and the QML texts (`gui.ftl`) are loaded together per language.

use whinchat_protocol::i18n::{FluentArgs, Localizer};

const SOURCES: &[(&str, &str)] = &[
    ("en", include_str!("../../locales/en/core.ftl")),
    ("en", include_str!("../../locales/en/gui.ftl")),
    ("de", include_str!("../../locales/de/core.ftl")),
    ("de", include_str!("../../locales/de/gui.ftl")),
    ("fr", include_str!("../../locales/fr/core.ftl")),
    ("fr", include_str!("../../locales/fr/gui.ftl")),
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
    fn all_languages_load_and_answer() {
        let (en, de, fr) = (localizer("en"), localizer("de"), localizer("fr"));
        assert_eq!((de.language(), fr.language()), ("de", "fr"));
        assert_eq!(translate(&en, "presence-dnd", None), "Do not disturb");
        assert_eq!(translate(&de, "presence-dnd", None), "Nicht stören");
        assert_eq!(translate(&fr, "presence-dnd", None), "Ne pas déranger");
    }

    #[test]
    fn every_error_and_presence_key_exists_in_every_language() {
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
        )
        .chain(["core-area-suggest-work", "core-area-suggest-private"].map(String::from));
        let en = localizer("en");
        for lang in ["de", "fr"] {
            let loc = localizer(lang);
            for k in keys.clone() {
                assert!(en.lookup(&k, None).is_some(), "en {k}");
                assert!(loc.lookup(&k, None).is_some(), "{lang} {k}");
                if k != "presence-offline" {
                    assert_ne!(en.tr(&k), loc.tr(&k), "{lang} {k} is translated");
                }
            }
        }
    }

    /// The `$variables` of every message, per language: a translation that drops or
    /// renames one would show a broken text.
    #[test]
    fn translations_use_the_variables_of_the_source() {
        fn vars(src: &str) -> std::collections::BTreeMap<String, Vec<String>> {
            let mut out = std::collections::BTreeMap::<String, Vec<String>>::new();
            let mut key = String::new();
            for line in src.lines().filter(|l| !l.starts_with('#')) {
                if let Some((k, _)) = line.split_once(" =").filter(|(k, _)| !k.starts_with(' ')) {
                    key = k.to_string();
                    out.entry(key.clone()).or_default();
                }
                let mut rest = line;
                while let Some(i) = rest.find('$') {
                    let name: String = rest[i + 1..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    out.entry(key.clone()).or_default().push(name);
                    rest = &rest[i + 1..];
                }
            }
            for v in out.values_mut() {
                v.sort();
                v.dedup();
            }
            out
        }
        for file in ["core", "gui"] {
            let read = |l: &str| {
                let p = format!("{}/locales/{l}/{file}.ftl", env!("CARGO_MANIFEST_DIR"));
                vars(&std::fs::read_to_string(p).unwrap())
            };
            let en = read("en");
            for lang in ["de", "fr"] {
                assert_eq!(read(lang), en, "{lang}/{file}.ftl differs from en");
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
    fn french_texts_use_tu_and_mark_the_machine_translation() {
        let fr = localizer("fr");
        for k in [
            "error-session-expired",
            "error-network",
            "error-permission-denied",
        ] {
            let t = fr.tr(k).to_lowercase();
            assert!(!t.contains("vous") && !t.contains("votre"), "{t}");
        }
        for f in ["core", "gui"] {
            let p = format!("{}/locales/fr/{f}.ftl", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(p).unwrap();
            assert!(text.starts_with("# Machine translated"), "{f}");
            // No text addresses the person formally ("rendez-vous" is a noun).
            for l in text.lines().filter(|l| !l.starts_with('#')) {
                let l = l.to_lowercase().replace("rendez-vous", "");
                assert!(
                    !l.split(|c: char| !c.is_alphabetic())
                        .any(|w| matches!(w, "vous" | "votre" | "vos" | "veuillez")),
                    "{f}: {l}"
                );
            }
            // Every group heading says so, too.
            for h in text.lines().filter(|l| l.starts_with("## ")) {
                assert!(h.starts_with("## Machine translated"), "{h}");
            }
        }
    }

    #[test]
    fn the_network_page_says_proxy_once_and_plugins_like_the_plugin_page() {
        for (lang, other_word) in [
            ("en", "Extension"),
            ("de", "Erweiterung"),
            ("fr", "extension"),
        ] {
            let l = localizer(lang);
            assert_ne!(l.tr("net-proxy-mode"), l.tr("net-proxy-title"), "{lang}");
            assert!(
                l.tr("settings-page-plugins").starts_with("Plugin"),
                "{lang}"
            );
            for k in [
                "net-path-plugins",
                "net-proxy-note",
                "policy-rule-require-proxy",
            ] {
                let t = l.tr(k);
                assert!(
                    !t.contains(other_word) && !t.contains(&other_word.to_lowercase()),
                    "{lang} {k}: {t}"
                );
            }
        }
    }

    /// The legends (help, security settings) list the level "Quantum-safe", which no backend
    /// reaches (no post-quantum end-to-end encryption, R-08): its hint must say so.
    #[test]
    fn the_quantum_safe_hint_says_that_no_account_type_reaches_it() {
        for (lang, says) in [
            ("en", "No account type reaches this level yet"),
            ("de", "Noch keine Kontoart erreicht diese Stufe"),
            ("fr", "Aucun type de compte n'atteint encore ce niveau"),
        ] {
            let t = localizer(lang).tr("level-quantum-hint");
            assert!(t.contains(says), "{lang}: {t}");
        }
    }

    /// Pictures at addresses in a message are never loaded (they stay links); the switch only
    /// holds back the link previews a service made. The hints must not promise otherwise.
    #[test]
    fn the_external_content_hints_do_not_promise_pictures_after_a_click() {
        for (lang, picture, link) in [
            ("en", "Images", "link"),
            ("de", "Bilder und GIFs", "Link"),
            ("fr", "images et GIF", "lien"),
        ] {
            let l = localizer(lang);
            for k in [
                "privacy-external-on-click-hint",
                "wizard-privacy-external-hint",
            ] {
                let t = l.tr(k);
                assert!(
                    !t.contains(picture) && !t.contains("GIF"),
                    "{lang} {k}: {t}"
                );
                assert!(t.contains(link), "{lang} {k}: {t}");
            }
        }
    }

    /// Matrix, read receipts off: nobody else sees what was read, the homeserver keeps the read
    /// position for the person's devices. The data sheet says both, in every language.
    #[test]
    fn the_matrix_read_receipts_note_says_who_sees_the_read_position() {
        for (lang, parts) in [
            (
                "en",
                [
                    "other people do not see what you have read",
                    "homeserver still stores",
                    "devices stay in sync",
                ],
            ),
            (
                "de",
                [
                    "sehen andere Teilnehmer nicht, was du gelesen hast",
                    "Dein Homeserver speichert deinen Lesestand weiterhin",
                    "damit deine Geräte synchron bleiben",
                ],
            ),
            (
                "fr",
                [
                    "les autres participants ne voient pas ce que tu as lu",
                    "serveur d'accueil enregistre toujours",
                    "appareils restent synchronisés",
                ],
            ),
        ] {
            let t = localizer(lang).tr("sheet-note-matrix-read-receipts");
            for part in parts {
                assert!(t.contains(part), "{lang}: {t}");
            }
        }
    }

    #[test]
    fn every_backend_has_a_name_and_a_hint_in_every_language() {
        for lang in ["en", "de", "fr"] {
            let l = localizer(lang);
            for id in ["corp", "talk", "matrix", "teamserver"] {
                for key in [format!("backend-{id}"), format!("backend-{id}-hint")] {
                    assert_ne!(l.tr(&key), key, "{lang}: {key}");
                }
            }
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
