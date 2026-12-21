//! Localisation with Fluent. English is the default and the fallback.
//!
//! Texts live in `locales/<language>/main.ftl`. To add a language, put its
//! file there and list it in [`LOCALES`]; a message missing in that language
//! is shown in English. A backend with texts of its own passes its files to
//! [`Localizer::with_sources`]; they are read after the protocol's own, so a
//! message id defined twice takes the later definition.

pub use fluent_bundle::FluentArgs;
use fluent_bundle::FluentResource;
use fluent_bundle::concurrent::FluentBundle;
use unic_langid::LanguageIdentifier;

/// The languages that ship: language tag and Fluent source.
pub const LOCALES: &[(&str, &str)] = &[
    ("en", include_str!("../locales/en/main.ftl")),
    ("de", include_str!("../locales/de/main.ftl")),
    ("fr", include_str!("../locales/fr/main.ftl")),
];

/// Looks messages up for one language, with English behind it.
pub struct Localizer {
    primary: Option<FluentBundle<FluentResource>>,
    english: FluentBundle<FluentResource>,
    language: String,
}

impl Localizer {
    /// A localizer for `requested` (a language tag such as `de` or
    /// `de-AT`); a language that does not ship gives English.
    pub fn new(requested: &str) -> Self {
        Self::with_sources(requested, &[])
    }

    /// Like [`Localizer::new`], with more sources (language tag and Fluent
    /// text) read after the protocol's own.
    pub fn with_sources(requested: &str, extra: &[(&str, &str)]) -> Self {
        let sources: Vec<(&str, &str)> = LOCALES.iter().chain(extra).copied().collect();
        let english = bundle("en", &sources).expect("the English texts ship with the crate");
        let primary = requested
            .parse::<LanguageIdentifier>()
            .ok()
            .filter(|l| l.language.as_str() != "en")
            .and_then(|l| bundle(l.language.as_str(), &sources));
        let language = match (&primary, requested.parse::<LanguageIdentifier>()) {
            (Some(_), Ok(l)) => l.language.to_string(),
            _ => "en".to_string(),
        };
        Self {
            primary,
            english,
            language,
        }
    }

    /// The language the texts are in: the requested one when it ships, else
    /// `en`.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// English only.
    pub fn english() -> Self {
        Self::new("en")
    }

    /// The text of message `id`; the id itself when no language has it.
    pub fn tr(&self, id: &str) -> String {
        self.lookup(id, None).unwrap_or_else(|| id.to_string())
    }

    /// The text of message `id` with its arguments filled in.
    pub fn tr_args(&self, id: &str, args: &FluentArgs) -> String {
        self.lookup(id, Some(args))
            .unwrap_or_else(|| id.to_string())
    }

    /// The text of message `id` in the language, else in English; none when
    /// no language has the message.
    pub fn lookup(&self, id: &str, args: Option<&FluentArgs>) -> Option<String> {
        for b in self.primary.iter().chain([&self.english]) {
            if let Some(pattern) = b.get_message(id).and_then(|m| m.value()) {
                let mut errors = Vec::new();
                return Some(b.format_pattern(pattern, args, &mut errors).into_owned());
            }
        }
        None
    }
}

impl Default for Localizer {
    fn default() -> Self {
        Self::english()
    }
}

fn bundle(language: &str, sources: &[(&str, &str)]) -> Option<FluentBundle<FluentResource>> {
    let id: LanguageIdentifier = language.parse().ok()?;
    let mut b = FluentBundle::new_concurrent(vec![id]);
    // Plain text for terminals and widgets: no Unicode isolation marks.
    b.set_use_isolating(false);
    let mut found = false;
    for (_, source) in sources.iter().filter(|(tag, _)| *tag == language) {
        let resource = FluentResource::try_new((*source).to_string()).ok()?;
        b.add_resource_overriding(resource);
        found = true;
    }
    found.then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(n: i64) -> FluentArgs<'static> {
        let mut a = FluentArgs::new();
        a.set("count", n);
        a
    }

    #[test]
    fn english_is_the_default() {
        let l = Localizer::default();
        assert_eq!(l.tr("unknown-user"), "Unknown user");
        let mut a = FluentArgs::new();
        a.set("name", "Ann");
        assert_eq!(l.tr_args("you-suffix", &a), "Ann (You)");
    }

    #[test]
    fn plurals_follow_the_language_rules() {
        let l = Localizer::english();
        assert_eq!(l.tr_args("unread-messages", &count(1)), "1 unread message");
        assert_eq!(l.tr_args("unread-messages", &count(3)), "3 unread messages");
    }

    #[test]
    fn a_language_that_does_not_ship_gives_english() {
        assert_eq!(Localizer::new("xx").tr("unknown-user"), "Unknown user");
        assert_eq!(
            Localizer::new("not a tag!").tr("unknown-user"),
            "Unknown user"
        );
    }

    #[test]
    fn an_unknown_message_shows_its_id() {
        assert_eq!(
            Localizer::english().tr("no-such-message"),
            "no-such-message"
        );
    }

    #[test]
    fn a_shipped_language_is_used_and_falls_back_to_english() {
        let l = Localizer::new("de-AT");
        assert_eq!(l.language(), "de");
        assert_eq!(l.tr("unknown-user"), "Unbekannter Nutzer");
        assert_eq!(
            l.tr_args("unread-messages", &count(1)),
            "1 ungelesene Nachricht"
        );
        assert_eq!(
            l.tr_args("unread-messages", &count(0)),
            "0 ungelesene Nachrichten"
        );
        // Missing in German: the English text.
        let extra = [("en", "only-english = English text\n"), ("de", "")];
        let l = Localizer::with_sources("de", &extra);
        assert_eq!(l.tr("only-english"), "English text");
        assert_eq!(Localizer::new("xx").language(), "en");
    }

    #[test]
    fn extra_sources_are_read_after_the_own_ones() {
        let extra = [
            ("en", "own = One\nunknown-user = Nobody\n"),
            ("de", "own = Eins\n"),
        ];
        let en = Localizer::with_sources("en", &extra);
        assert_eq!(en.tr("own"), "One");
        assert_eq!(en.tr("unknown-user"), "Nobody");
        let de = Localizer::with_sources("de", &extra);
        assert_eq!(de.tr("own"), "Eins");
        assert_eq!(de.lookup("no-such-message", None), None);
    }

    #[test]
    fn plural_categories_follow_cldr() {
        // Polish has one, few, many and other; English and German only one
        // and other.
        let pl = [(
            "pl",
            "m = { $n ->\n [one] one\n [few] few\n [many] many\n *[other] other\n }\n",
        )];
        let l = Localizer::with_sources("pl", &pl);
        let at = |n: i64| {
            let mut a = FluentArgs::new();
            a.set("n", n);
            l.tr_args("m", &a)
        };
        assert_eq!(
            (at(1), at(2), at(5), at(22), at(112)),
            (
                "one".into(),
                "few".into(),
                "many".into(),
                "few".into(),
                "many".into()
            )
        );
        // English and German: only 1 is "one", 0 is "other".
        for lang in ["en", "de"] {
            let l = Localizer::with_sources(
                lang,
                &[(lang, "m = { $n ->\n [one] one\n *[other] other\n }\n")],
            );
            let at = |n: i64| {
                let mut a = FluentArgs::new();
                a.set("n", n);
                l.tr_args("m", &a)
            };
            assert_eq!(
                (at(0), at(1), at(2)),
                ("other".into(), "one".into(), "other".into()),
                "{lang}"
            );
        }
    }

    #[test]
    fn french_counts_zero_and_one_as_singular() {
        let l = Localizer::new("fr");
        assert_eq!(l.language(), "fr");
        assert_eq!(l.tr("unknown-user"), "Utilisateur inconnu");
        assert_eq!(l.tr_args("unread-messages", &count(0)), "0 message non lu");
        assert_eq!(l.tr_args("unread-messages", &count(1)), "1 message non lu");
        assert_eq!(
            l.tr_args("unread-messages", &count(2)),
            "2 messages non lus"
        );
    }

    #[test]
    fn every_shipped_file_parses_without_errors() {
        for (tag, source) in LOCALES {
            assert!(
                FluentResource::try_new((*source).to_string()).is_ok(),
                "{tag}"
            );
        }
    }
}
