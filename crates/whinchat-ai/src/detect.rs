//! Which language a text is in, on the device (`whatlang`: pure Rust, MIT, trigram statistics,
//! no model download, no network). Only a reliable answer for a language that has a code of
//! two letters is returned; otherwise the person picks the source language.

use whatlang::{Lang, detect};

/// The shortest text (characters) that is looked at: shorter texts are guesses.
pub const MIN_CHARS: usize = 12;
/// Only the start of a long text is looked at.
const SAMPLE_CHARS: usize = 2_000;

/// The ISO 639-1 code of the language of `text`, if it is clear.
pub fn language_of(text: &str) -> Option<&'static str> {
    let sample: String = text.chars().take(SAMPLE_CHARS).collect();
    if sample.chars().count() < MIN_CHARS {
        return None;
    }
    let info = detect(&sample)?;
    info.is_reliable().then(|| iso1(info.lang())).flatten()
}

fn iso1(l: Lang) -> Option<&'static str> {
    Some(match l {
        Lang::Eng => "en",
        Lang::Deu => "de",
        Lang::Fra => "fr",
        Lang::Spa => "es",
        Lang::Ita => "it",
        Lang::Por => "pt",
        Lang::Nld => "nl",
        Lang::Pol => "pl",
        Lang::Rus => "ru",
        Lang::Ukr => "uk",
        Lang::Ces => "cs",
        Lang::Slk => "sk",
        Lang::Hun => "hu",
        Lang::Ron => "ro",
        Lang::Bul => "bg",
        Lang::Swe => "sv",
        Lang::Dan => "da",
        Lang::Fin => "fi",
        Lang::Tur => "tr",
        Lang::Ell => "el",
        Lang::Cat => "ca",
        Lang::Hrv => "hr",
        Lang::Lit => "lt",
        Lang::Lav => "lv",
        Lang::Est => "et",
        Lang::Slv => "sl",
        Lang::Ara => "ar",
        Lang::Heb => "he",
        Lang::Hin => "hi",
        Lang::Jpn => "ja",
        Lang::Kor => "ko",
        Lang::Vie => "vi",
        Lang::Ind => "id",
        Lang::Pes => "fa",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_texts_are_recognised() {
        assert_eq!(
            language_of("This is a perfectly ordinary English sentence about the weather."),
            Some("en")
        );
        assert_eq!(
            language_of("Das ist ein ganz gewöhnlicher deutscher Satz über das Wetter von heute."),
            Some("de")
        );
        assert_eq!(
            language_of("Ceci est une phrase française tout à fait ordinaire sur le temps."),
            Some("fr")
        );
    }

    #[test]
    fn short_or_unclear_texts_give_no_answer() {
        assert_eq!(language_of(""), None);
        assert_eq!(language_of("ok"), None);
        assert_eq!(language_of("12345 67890 !!!! ????"), None);
        assert_eq!(
            language_of("\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}"),
            None
        );
    }
}
