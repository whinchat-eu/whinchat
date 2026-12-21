//! The fuzzy matcher of the command palette: a pure function of two strings.
//!
//! The query matches when its characters (white space ignored) appear in the text in
//! order. Among the ways to place them, the best one counts: characters right after
//! each other, at the start of a word or at the very start of the text score high,
//! gaps cost a little. Case and the usual Latin accents are folded, so `muller` finds
//! "Müller". Input is bounded (long text is cut), so the work per call is bounded too.

/// Text longer than this many characters is cut before it is matched.
pub const MAX_TEXT_CHARS: usize = 200;
/// A query longer than this many characters matches nothing.
pub const MAX_QUERY_CHARS: usize = 64;

const MATCH: i64 = 16;
const CONSECUTIVE: i64 = 24;
const WORD_START: i64 = 16;
const TEXT_START: i64 = 8;
const GAP: i64 = 1;
const NONE: i64 = i64::MIN / 4;

/// One character in a comparable form: lower case, a Latin accent removed.
fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'į' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ś' | 'š' | 'ß' => 's',
        'ź' | 'ż' | 'ž' => 'z',
        'ł' => 'l',
        'ď' | 'đ' => 'd',
        'ř' => 'r',
        'ť' => 't',
        _ => c,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
}

/// How well `query` matches `text`: `None` for no match, otherwise a score where higher
/// is better. An empty query (or one of only white space) matches everything with 0.
pub fn score(query: &str, text: &str) -> Option<i64> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(fold)
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    if q.len() > MAX_QUERY_CHARS {
        return None;
    }
    let raw: Vec<char> = text.chars().take(MAX_TEXT_CHARS).collect();
    let t: Vec<char> = raw.iter().copied().map(fold).collect();
    if q.len() > t.len() {
        return None;
    }
    // `bonus[j]`: what a match at text position j earns for where it is.
    let bonus: Vec<i64> = (0..t.len())
        .map(|j| {
            let start = j == 0 || !is_word_char(raw[j - 1]);
            let camel = j > 0 && raw[j - 1].is_lowercase() && raw[j].is_uppercase();
            MATCH
                + if start || camel { WORD_START } else { 0 }
                + if j == 0 { TEXT_START } else { 0 }
        })
        .collect();
    // best[j]: the best score with the current query character placed at text position j.
    let mut best: Vec<i64> = (0..t.len())
        .map(|j| {
            if t[j] == q[0] {
                bonus[j] - GAP * i64::try_from(j.min(8)).unwrap_or(8)
            } else {
                NONE
            }
        })
        .collect();
    for &qc in &q[1..] {
        let mut next = vec![NONE; t.len()];
        // `gapped`: the best earlier placement not directly before j, minus the gap so far.
        let mut gapped = NONE;
        for j in 1..t.len() {
            // Position j-2 and before are now a gap away from j; j-1 is adjacent.
            if j >= 2 {
                gapped = gapped.saturating_sub(GAP).max(best[j - 2] - GAP);
            }
            if t[j] != qc {
                continue;
            }
            let adjacent = if best[j - 1] > NONE {
                best[j - 1] + CONSECUTIVE
            } else {
                NONE
            };
            let from = adjacent.max(gapped);
            if from > NONE {
                next[j] = from + bonus[j];
            }
        }
        best = next;
    }
    let top = best.into_iter().max().filter(|s| *s > NONE)?;
    let folded: String = t.iter().collect();
    let whole: String = q.iter().collect();
    let extra = if folded == whole {
        100
    } else if folded.starts_with(&whole) {
        40
    } else {
        0
    };
    Some(top + extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same score by trying every placement (small inputs only).
    fn brute(query: &str, text: &str) -> Option<i64> {
        let q: Vec<char> = query
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(fold)
            .collect();
        if q.is_empty() {
            return Some(0);
        }
        let raw: Vec<char> = text.chars().take(MAX_TEXT_CHARS).collect();
        let t: Vec<char> = raw.iter().copied().map(fold).collect();
        let bonus = |j: usize| {
            let start = j == 0 || !is_word_char(raw[j - 1]);
            let camel = j > 0 && raw[j - 1].is_lowercase() && raw[j].is_uppercase();
            MATCH
                + if start || camel { WORD_START } else { 0 }
                + if j == 0 { TEXT_START } else { 0 }
        };
        fn go(
            q: &[char],
            t: &[char],
            at: usize,
            prev: Option<usize>,
            bonus: &dyn Fn(usize) -> i64,
        ) -> Option<i64> {
            let Some((&c, rest)) = q.split_first() else {
                return Some(0);
            };
            let mut best: Option<i64> = None;
            for j in at..t.len() {
                if t[j] != c {
                    continue;
                }
                let step = match prev {
                    None => bonus(j) - GAP * i64::try_from(j.min(8)).unwrap(),
                    Some(p) if j == p + 1 => bonus(j) + CONSECUTIVE,
                    Some(p) => bonus(j) - GAP * i64::try_from(j - p - 1).unwrap(),
                };
                if let Some(tail) = go(rest, t, j + 1, Some(j), bonus) {
                    best = best.max(Some(step + tail));
                }
            }
            best
        }
        let top = go(&q, &t, 0, None, &bonus)?;
        let folded: String = t.iter().collect();
        let whole: String = q.iter().collect();
        let extra = if folded == whole {
            100
        } else if folded.starts_with(&whole) {
            40
        } else {
            0
        };
        Some(top + extra)
    }

    #[test]
    fn an_empty_query_matches_everything_with_zero() {
        assert_eq!(score("", "anything"), Some(0));
        assert_eq!(score("  \t", "anything"), Some(0));
        assert_eq!(score("", ""), Some(0));
    }

    #[test]
    fn no_match_is_none() {
        assert_eq!(score("xyz", "settings"), None);
        assert_eq!(score("sg", "gs"), None, "order matters");
        assert_eq!(score("abc", "ab"), None, "query longer than the text");
        assert_eq!(score("a", ""), None);
        assert_eq!(
            score(&"a".repeat(MAX_QUERY_CHARS + 1), &"a".repeat(100)),
            None
        );
    }

    #[test]
    fn ranking_prefers_exact_prefix_consecutive_and_word_starts() {
        let exact = score("settings", "Settings").unwrap();
        let prefix = score("set", "Settings").unwrap();
        let inside = score("tti", "Settings").unwrap();
        let scattered = score("sgs", "Settings").unwrap();
        assert!(exact > prefix && prefix > inside && inside > scattered);
        // The start of a word beats the middle of one.
        let word = score("dnd", "Do not disturb (DND)").unwrap();
        let mid = score("dnd", "Wonderland").unwrap();
        assert!(word > mid);
        // A shorter text with the same match wins over a longer one with a longer gap.
        assert!(score("pr", "Privacy").unwrap() > score("pr", "Open the properties").unwrap());
        // Initials of words work.
        assert!(score("ol", "Open Later view").is_some());
        assert!(score("ds", "Do not disturb settings").unwrap() > 0);
    }

    #[test]
    fn case_and_accents_are_folded() {
        assert!(score("MULLER", "Müller").is_some());
        assert!(score("muller", "MÜLLER").is_some());
        assert!(score("ü", "Muller").is_some());
        assert!(score("cafe", "Café du Monde").is_some());
        // The sharp s is a letter of its own, not "ss".
        assert!(score("stra", "Straße").is_some());
        assert!(score("strasse", "Straße").is_none());
        // Not Latin: no folding, but exact characters match.
        assert!(score("привет", "Привет, мир").is_some());
        assert!(score("日本", "日本語のチャット").is_some());
        assert!(score("日本", "中国語").is_none());
    }

    #[test]
    fn hostile_input_stays_bounded_and_does_not_panic() {
        let long = "a".repeat(100_000);
        assert!(score("aaaa", &long).is_some());
        assert!(score("b", &long).is_none());
        let emoji = "😀".repeat(500);
        assert!(score("😀😀", &emoji).is_some());
        assert!(score("\u{0}\u{1}", "\u{0}\u{1}").is_some());
        // Combining marks and the replacement character are only characters.
        assert!(score("e\u{301}", "e\u{301}x").is_some());
        assert!(score("\u{fffd}", "x\u{fffd}").is_some());
    }

    #[test]
    fn it_agrees_with_trying_every_placement() {
        let texts = [
            "Settings",
            "Do not disturb",
            "aaa",
            "abab",
            "Open Reply Later",
            "Müller Straße",
            "a-b_c d",
            "xyzzy",
            "",
        ];
        let queries = [
            "", "s", "set", "aa", "ab", "ba", "dn", "orl", "ms", "ss", "z", "yy",
        ];
        for t in texts {
            for q in queries {
                assert_eq!(score(q, t), brute(q, t), "query {q:?} in {t:?}");
            }
        }
    }
}
