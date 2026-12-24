//! Suggestions for a new account's label, colour and abbreviation. The person
//! can change all of them; this only saves typing.

use super::store::{MAX_ABBR, MAX_LABEL};

/// Distinct, readable with white text.
pub const PALETTE: [&str; 12] = [
    "#2563eb", "#dc2626", "#16a34a", "#d97706", "#7c3aed", "#0891b2", "#db2777", "#65a30d",
    "#ea580c", "#4f46e5", "#0d9488", "#b45309",
];

fn fnv(text: &str) -> u64 {
    text.to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// A palette colour that follows from `seed`; the first colour not in `used`
/// from there on, so accounts differ while the palette lasts.
pub fn colour_for(seed: &str, used: &[String]) -> String {
    let start = usize::try_from(fnv(seed) % PALETTE.len() as u64).unwrap_or(0);
    (0..PALETTE.len())
        .map(|i| PALETTE[(start + i) % PALETTE.len()])
        .find(|c| !used.iter().any(|u| u.eq_ignore_ascii_case(c)))
        .unwrap_or(PALETTE[start])
        .to_string()
}

/// Up to three characters: initials of the first words, or the first letters.
pub fn abbr_for(label: &str) -> String {
    let words: Vec<&str> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let take = |n: usize, w: &str| w.chars().take(n).collect::<String>();
    let abbr = match words.as_slice() {
        [] => "?".to_string(),
        [one] => take(2, one),
        [a, b, ..] => format!("{}{}", take(1, a), take(1, b)),
    };
    abbr.to_uppercase().chars().take(MAX_ABBR).collect()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase().collect::<String>() + c.as_str()
    })
}

/// The name of an organisation or server that an account belongs to, as far as
/// it shows: the first label of the host of `server`, or the first label of
/// the domain of a sign-in name (`name@domain`) in `display_name`; else the
/// display name itself.
pub fn label_for(server: Option<&str>, display_name: &str) -> String {
    let host_label = |host: &str| {
        let host = host
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://");
        let host = host.split(['/', ':', '?', '#']).next().unwrap_or("");
        host.split('.').find(|l| !l.is_empty()).map(capitalise)
    };
    let from_name = || {
        let (_, domain) = display_name.rsplit_once('@')?;
        host_label(domain.trim_end_matches(['>', ')', ' ']))
    };
    let label = server
        .and_then(host_label)
        .or_else(from_name)
        .unwrap_or_else(|| display_name.trim().to_string());
    label.chars().take(MAX_LABEL).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_come_from_the_server_or_the_domain_else_the_name() {
        assert_eq!(
            label_for(Some("https://cloud.example.invalid/x"), "Ann"),
            "Cloud"
        );
        assert_eq!(label_for(Some("chat.example.invalid:8443"), "Ann"), "Chat");
        assert_eq!(
            label_for(None, "Ann Example <ann@contoso.example.invalid>"),
            "Contoso"
        );
        assert_eq!(label_for(None, "ann@fabrikam.invalid"), "Fabrikam");
        assert_eq!(label_for(None, "  Ann Example "), "Ann Example");
        assert_eq!(label_for(Some(""), "Ann"), "Ann");
    }

    #[test]
    fn abbreviations_are_initials_or_first_letters() {
        assert_eq!(abbr_for("Ann Example"), "AE");
        assert_eq!(abbr_for("Contoso"), "CO");
        assert_eq!(abbr_for("x"), "X");
        assert_eq!(abbr_for("a b c d"), "AB");
        assert_eq!(
            abbr_for("ßß"),
            "SSS",
            "within the stored limit after the case change"
        );
        assert_eq!(abbr_for("..."), "?");
        assert_eq!(abbr_for("élan"), "ÉL");
    }

    #[test]
    fn colours_are_deterministic_and_avoid_used_ones() {
        let a = colour_for("Contoso", &[]);
        assert_eq!(a, colour_for("contoso", &[]));
        assert!(PALETTE.contains(&a.as_str()));
        let b = colour_for("Contoso", std::slice::from_ref(&a));
        assert_ne!(a, b);
        let all: Vec<String> = PALETTE.iter().map(ToString::to_string).collect();
        assert_eq!(colour_for("Contoso", &all), a, "palette used up: repeat");
    }
}
