//! Tokenising and folding for the search index.
//!
//! A token is a run of letters and digits (Unicode aware); every ideograph and
//! kana is a token of its own because such scripts have no spaces. Tokens are
//! lower-cased and folded: diacritics of the Latin scripts used in German and
//! French (and their neighbours) are dropped (`é` is `e`, `ä` is `a`), `ß` is
//! `ss`, `æ` is `ae`, `œ` is `oe`. The folding works character by character, so the
//! byte range of a token in the original text stays known (for snippets).

/// The longest token that is kept, in characters. A longer run is cut.
pub const MAX_TOKEN_CHARS: usize = 64;

/// A token with its byte range in the text it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tok {
    pub norm: String,
    pub start: usize,
    pub end: usize,
}

fn is_combining(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}')
}

fn is_ideograph(c: char) -> bool {
    matches!(c,
        '\u{3040}'..='\u{30FF}' // kana
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}' // hangul syllables
        | '\u{20000}'..='\u{2FFFF}')
}

/// Appends the folded form of `c` (lower case, no diacritic) to `out`.
pub fn fold_char(c: char, out: &mut String) {
    for l in c.to_lowercase() {
        match l {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'æ' => out.push_str("ae"),
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => out.push('c'),
            'ď' | 'đ' => out.push('d'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => out.push('e'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => out.push('g'),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => out.push('i'),
            'ĺ' | 'ľ' | 'ł' | 'ļ' => out.push('l'),
            'ñ' | 'ń' | 'ň' | 'ņ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => out.push('o'),
            'œ' => out.push_str("oe"),
            'ŕ' | 'ř' | 'ŗ' => out.push('r'),
            'ś' | 'ŝ' | 'š' | 'ş' => out.push('s'),
            'ß' => out.push_str("ss"),
            'ť' | 'ţ' => out.push('t'),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => out.push('u'),
            'ý' | 'ÿ' | 'ŷ' => out.push('y'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            c if is_combining(c) => {}
            c => out.push(c),
        }
    }
}

/// The folded form of a whole string (all characters kept).
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        fold_char(c, &mut out);
    }
    out
}

/// The tokens of `text` in order.
pub fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut open: Option<(usize, String, usize)> = None; // start, norm, chars
    let close = |open: &mut Option<(usize, String, usize)>, end: usize, out: &mut Vec<Tok>| {
        if let Some((start, norm, _)) = open.take()
            && !norm.is_empty()
        {
            out.push(Tok { norm, start, end });
        }
    };
    for (i, c) in text.char_indices() {
        if is_ideograph(c) {
            close(&mut open, i, &mut out);
            let mut norm = String::new();
            fold_char(c, &mut norm);
            out.push(Tok {
                norm,
                start: i,
                end: i + c.len_utf8(),
            });
        } else if c.is_alphanumeric() || (is_combining(c) && open.is_some()) {
            let (_, norm, n) = open.get_or_insert_with(|| (i, String::new(), 0));
            if *n < MAX_TOKEN_CHARS {
                fold_char(c, norm);
                *n += 1;
            }
        } else {
            close(&mut open, i, &mut out);
        }
    }
    close(&mut open, text.len(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norms(t: &str) -> Vec<String> {
        tokens(t).into_iter().map(|t| t.norm).collect()
    }

    #[test]
    fn folds_german_and_french_letters() {
        assert_eq!(norms("Müller Straße Äpfel"), ["muller", "strasse", "apfel"]);
        assert_eq!(
            norms("Élève à l'école, cœur"),
            ["eleve", "a", "l", "ecole", "coeur"]
        );
        assert_eq!(fold("ÀÉÎÕÜ"), "aeiou");
    }

    #[test]
    fn combining_marks_are_dropped_and_stay_inside_the_token() {
        assert_eq!(norms("cafe\u{0301} au lait"), ["cafe", "au", "lait"]);
    }

    #[test]
    fn ranges_point_into_the_original_text() {
        let text = "Grüße aus Köln";
        for t in tokens(text) {
            assert!(text.is_char_boundary(t.start) && text.is_char_boundary(t.end));
        }
        let t = &tokens(text)[2];
        assert_eq!(&text[t.start..t.end], "Köln");
    }

    #[test]
    fn ideographs_are_single_tokens_and_punctuation_splits() {
        assert_eq!(
            norms("日本語 text-with_parts 42"),
            ["日", "本", "語", "text", "with", "parts", "42"]
        );
    }

    #[test]
    fn a_very_long_run_is_cut() {
        let t = "a".repeat(500);
        assert_eq!(tokens(&t)[0].norm.len(), MAX_TOKEN_CHARS);
    }

    #[test]
    fn empty_and_symbol_only_text_has_no_tokens() {
        assert!(tokens("").is_empty());
        assert!(tokens("  !!! --- ").is_empty());
    }
}
