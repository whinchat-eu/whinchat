//! Localisation with Fluent. English is the default and the fallback.
//!
//! Texts live in `locales/<language>/main.ftl`. To add a language, put its
//! file there and list it in [`LOCALES`]; a message missing in that language
//! is shown in English.

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use unic_langid::LanguageIdentifier;

/// The languages that ship: language tag and Fluent source.
const LOCALES: &[(&str, &str)] = &[("en", include_str!("../locales/en/main.ftl"))];

/// Looks messages up for one language, with English behind it.
pub struct Localizer {
    primary: Option<FluentBundle<FluentResource>>,
    english: FluentBundle<FluentResource>,
}

impl Localizer {
    /// A localizer for `requested` (a language tag such as `de` or
    /// `de-AT`); a language that does not ship gives English.
    pub fn new(requested: &str) -> Self {
        let english = bundle("en").expect("the English texts ship with the crate");
        let primary = requested
            .parse::<LanguageIdentifier>()
            .ok()
            .filter(|l| l.language.as_str() != "en")
            .and_then(|l| bundle(l.language.as_str()));
        Self { primary, english }
    }

    /// English only.
    pub fn english() -> Self {
        Self::new("en")
    }

    /// The text of message `id`; the id itself when no language has it.
    pub fn tr(&self, id: &str) -> String {
        self.format(id, None)
    }

    /// The text of message `id` with its arguments filled in.
    pub fn tr_args(&self, id: &str, args: &FluentArgs) -> String {
        self.format(id, Some(args))
    }

    fn format(&self, id: &str, args: Option<&FluentArgs>) -> String {
        for b in self.primary.iter().chain([&self.english]) {
            if let Some(pattern) = b.get_message(id).and_then(|m| m.value()) {
                let mut errors = Vec::new();
                return b.format_pattern(pattern, args, &mut errors).into_owned();
            }
        }
        id.to_string()
    }
}

impl Default for Localizer {
    fn default() -> Self {
        Self::english()
    }
}

fn bundle(language: &str) -> Option<FluentBundle<FluentResource>> {
    let (_, source) = LOCALES.iter().find(|(tag, _)| *tag == language)?;
    let id: LanguageIdentifier = language.parse().ok()?;
    let resource = FluentResource::try_new((*source).to_string()).ok()?;
    let mut b = FluentBundle::new_concurrent(vec![id]);
    // Plain text for terminals and widgets: no Unicode isolation marks.
    b.set_use_isolating(false);
    b.add_resource(resource).ok()?;
    Some(b)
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
    fn every_shipped_file_parses_without_errors() {
        for (tag, source) in LOCALES {
            assert!(
                FluentResource::try_new((*source).to_string()).is_ok(),
                "{tag}"
            );
        }
    }
}
