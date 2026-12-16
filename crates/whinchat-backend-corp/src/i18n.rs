// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text lookup for the backend, on Fluent.
//!
//! The code asks for a text by its English source and, mostly, by the id the
//! text has in the service's own string catalogue (`messaging:k6wwmex4q`).
//! [`MESSAGES`] maps that id to a message in `locales/<language>/main.ftl`;
//! a text without a catalogue id ([`tr`]) is mapped by its source text. The
//! message ids are readable names (`title-event-group`); several catalogue
//! ids that read the same share one message. Texts with a count use the
//! Fluent variable `$n`; a duration is built from its parts (`$day`,
//! `$hour`, `$min`, `$sec`, ...) and the sum of them, `$total`. Words the
//! code fills in stay `%1`, `%2`... in the message and are put in by
//! [`fill`], so a translation may reorder them.
//!
//! The active language is process wide: [`install`] sets it, English is the
//! default and the fallback for a message a language lacks. When no message
//! is found at all, the English source text from the call site is used.

use crate::instance::Scoped;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

use whinchat_protocol::i18n::{FluentArgs, Localizer};

/// The backend's own texts: language tag and Fluent source.
const SOURCES: &[(&str, &str)] = &[
    ("en", include_str!("../locales/en/main.ftl")),
    ("de", include_str!("../locales/de/main.ftl")),
];

/// Catalogue id (or source text, for [`tr`]) and the message that carries it.
/// Sorted; `ids_are_mapped_to_existing_messages` checks it against the code
/// and the English file.
pub(crate) const MESSAGES: &[(&str, &str)] = &[
    ("Appear away", "presence-appear-away"),
    ("Appear offline", "presence-appear-offline"),
    ("Available", "presence-available"),
    ("Away", "presence-away"),
    ("Be right back", "presence-brb"),
    ("Busy", "presence-busy"),
    ("Do not disturb", "presence-dnd"),
    ("Image", "media-image"),
    ("Offline", "presence-offline"),
    ("Page", "tab-default-name"),
    (
        "Tab name cannot exceed 128 characters.",
        "tab-name-too-long",
    ),
    (
        "This message might not meet Teams standards. Edit it, and try again.",
        "send-spam-detected",
    ),
    ("Video Clip", "media-video"),
    ("calling:k1yau8i0o_mf", "duration-history-short"),
    ("calling:kc0xcnca0_mf", "duration-history-long"),
    ("channels:k2aqdncie", "layout-posts"),
    ("channels:k3wdxw87c", "layout-threads"),
    ("extensibility:k14gw10xb", "card-activity-text"),
    ("extensibility:k1eoad9j9", "tab-reload"),
    ("extensibility:k2h24475o", "card-image"),
    ("extensibility:k2ijjo685", "card-title"),
    ("extensibility:k3bpq3z6e", "tab-permissions"),
    ("extensibility:k4xy4e1nr", "card-section"),
    ("extensibility:k52ozwndw", "tab-rename"),
    ("extensibility:k5getf51n", "tab-settings"),
    ("extensibility:k5w6otyxa", "tab-remove"),
    ("extensibility:k69fise5l", "card-section-title"),
    ("extensibility:k6hbp3jub", "tab-copy-link"),
    ("extensibility:k6ydkp59e", "card-activity-title"),
    ("extensibility:k7gfc5tqi", "tab-name-duplicate"),
    ("extensibility:k7hld280c", "tab-name-required"),
    ("extensibility:k7ilh3scw", "card-text"),
    ("extensibility:k81ml4x3m", "card-activity-subtitle"),
    ("extensibility:k8l4foksj", "card-subtitle"),
    ("extensibility:k9hj5pgm9", "tab-open-browser"),
    ("extensibility:k9oizye16", "tab-expand"),
    ("extensibility:k9q77qg7z", "card-button-title"),
    ("extensibility:k9qgnmda4", "card-button-value"),
    ("extensibility:k9tl9vpwx", "tab-about"),
    ("extensibility:kb8ixr8m0", "tab-open-window"),
    ("extensibility:kbzcck3o9", "card-button"),
    ("extensibility:kh56lnq4", "card-section-text"),
    ("framework:k2nw9flpz", "tab-move-left"),
    ("framework:k33no5ehu_mf", "duration-full"),
    ("framework:k4ow0360", "tab-move-right"),
    ("meetingAnalytics:k31vmww9a_mf", "duration-attendance"),
    ("messaging:k109bb8vc", "recording-saved"),
    ("messaging:k15gdmlel", "group-name-removed"),
    ("messaging:k15klm2m", "send-failed-connection"),
    ("messaging:k1c3c454j", "member-access-lost-two"),
    ("messaging:k1f3u8vqg", "member-left-two"),
    ("messaging:k1gpt16py", "member-joined-two"),
    ("messaging:k1lv3xtga", "meeting-named"),
    ("messaging:k1rwm6emd", "preview-user-joined"),
    ("messaging:k1xbadgkh", "member-added-one"),
    ("messaging:k200fm25m", "recording-started-by"),
    ("messaging:k21d43hht", "title-planning-group"),
    ("messaging:k264iktk2", "recording-stopped"),
    ("messaging:k26w21lg5", "policy-chat-on"),
    ("messaging:k27xecwgd", "reaction-angry"),
    ("messaging:k2pmdi3ui_mf", "member-added-history-one"),
    ("messaging:k2v2b538c", "preview-recording-ready"),
    ("messaging:k2vd59ni8", "preview-user-added"),
    ("messaging:k2z6nhw6a", "preview-recording-stopped"),
    ("messaging:k30qn5jeo", "member-removed-two"),
    ("messaging:k31yglod4", "recording-auto-started"),
    ("messaging:k34873eb0", "member-lobby-two"),
    ("messaging:k39ouat4l", "send-retrying-network"),
    ("messaging:k3gjqxx0p", "group-renamed"),
    ("messaging:k3nvk42ug", "send-retrying-throttled"),
    ("messaging:k3u7d9nyw", "member-removed-by-two"),
    ("messaging:k3ux2uy0g", "member-access-lost-two"),
    ("messaging:k42649b7m", "recording-transcript"),
    ("messaging:k4d5lvwtt", "member-removed-by-one"),
    ("messaging:k4e5xa0ih", "reaction-like"),
    ("messaging:k4nx62cv2_mf", "member-added-history-two"),
    ("messaging:k4xrrdiu9", "app-added"),
    ("messaging:k4yt96aoj", "display-name-changed"),
    ("messaging:k5gsf29bb_mf", "duration-call"),
    ("messaging:k5hlqlh91", "backroom-planning-joined-more"),
    ("messaging:k5kbme8np", "member-added-two"),
    ("messaging:k5nuhgy7r", "recording-stopped-by"),
    (
        "messaging:k5uvpkgkc",
        "policy-external-limited-during-meeting",
    ),
    ("messaging:k5zwsygs5", "agent-added"),
    ("messaging:k60k3ka6p", "member-removed-two"),
    ("messaging:k6453g69", "member-left"),
    ("messaging:k69ip80jz", "backroom-event-joined-more"),
    ("messaging:k6bdhq3p5", "member-invited-two"),
    ("messaging:k6nyvxe9l", "recording-saved-to"),
    ("messaging:k6pfb94o4", "member-joined-one"),
    ("messaging:k6s8xcc48", "member-added-two"),
    ("messaging:k6wwmex4q", "title-event-group"),
    ("messaging:k73iwuyt6", "group-picture-changed"),
    ("messaging:k792viyfy_mf", "member-added-history-one"),
    ("messaging:k7bi3v5xj", "member-left-two"),
    ("messaging:k7brep05k", "member-removed-one"),
    ("messaging:k7cu8ni8u", "member-removed-by-one"),
    ("messaging:k7gd0qafj", "preview-transcript-ready"),
    ("messaging:k7i54d3hc", "preview-recording-started"),
    ("messaging:k7k6gmhup", "title-unknown"),
    ("messaging:k7tq6d4o3", "reaction-surprised"),
    ("messaging:k7xsi91tl_mf", "others-count"),
    ("messaging:k7zr2lj2", "member-access-lost-one"),
    ("messaging:k84c6snrv_mf", "member-added-history-two"),
    ("messaging:k87q18ol3", "send-retrying"),
    ("messaging:k892tawaq", "send-waiting"),
    ("messaging:k89lpmj2b", "member-removed-by-two"),
    ("messaging:k8dmn31tp", "preview-card"),
    ("messaging:k8l5b8qq8", "preview-image"),
    ("messaging:k8tfy1qp9", "backroom-planning-self-joined"),
    ("messaging:k8x71szs5", "member-joined-two"),
    ("messaging:k8xknh78u", "recording-started"),
    ("messaging:k9cj8pww5", "member-left"),
    ("messaging:k9d6qptd8", "preview-forwarded"),
    ("messaging:k9evf3jg0", "send-service-unavailable"),
    ("messaging:kaie41xa2", "title-just-me"),
    ("messaging:kajtcnui4", "backroom-planning-joined-more"),
    ("messaging:kamffwoum", "member-invited-two"),
    ("messaging:kaxpfkm2m", "reaction-heart"),
    ("messaging:kb4iz28jx", "notes-created"),
    ("messaging:kb6s4fm2d", "member-added-one"),
    ("messaging:kbg81yub9", "reaction-laugh"),
    ("messaging:kbhybxwjq", "reaction-sad"),
    ("messaging:kbk4x8bad", "send-failed-limit"),
    ("messaging:kbm1m6zlz", "member-lobby-two"),
    ("messaging:kbujpbm7d", "member-removed-by-two"),
    ("messaging:kc0p2glne_mf", "member-added-history-two"),
    ("messaging:kc2rbbia0", "backroom-event-self-joined"),
    ("messaging:kc7tejk6o", "recording-stopped-by-saving"),
    ("messaging:kca28i0jv", "policy-external-limited"),
    ("messaging:kcbe2kbc1", "member-added-two"),
    ("messaging:kcem7052n", "send-failed-too-large"),
    ("messaging:kcidl3hga", "member-lobby-one"),
    ("messaging:kcoyozfhd", "send-pending"),
    ("messaging:kcux3ubsg", "backroom-event-joined-more"),
    ("messaging:kd2pf534f", "backroom-event-joined-one"),
    ("messaging:kd4z24g30", "backroom-planning-joined-one"),
    ("messaging:kd83bbcs", "policy-external-limited"),
    ("messaging:kdk7w5x90", "policy-chat-off"),
    ("messaging:kdmtgu1af_mf", "member-added-history-two"),
    ("messaging:kdnv8u7ph", "preview-loop"),
    ("messaging:kdq26mx1z", "title-self-chat"),
    ("messaging:kdqyjg7h6", "member-left"),
    ("messaging:kdw0r96u", "member-removed-by-two"),
    ("messaging:kdx0yyor8", "recording-stopped-saving"),
    ("messaging:ke0fw4e3g", "member-added-two"),
    ("messaging:khq4h0ve", "policy-during-meeting-organizer"),
    ("messaging:kklbpo3c", "preview-bot-added"),
    ("messaging:kluxap89", "policy-during-meeting"),
    ("messaging:kmddh5x4", "unknown-user"),
    ("messaging:kmkig6iv", "send-failed"),
    ("messaging:kmpyz4yc", "preview-video"),
    ("messaging:kqnrat5b", "send-failed-threading"),
    ("messaging:ksqxfhn0", "send-failed-links"),
    ("messaging:ktajw8v_mf", "recording-expires"),
    ("messaging:kvs1jklf", "member-invited-one"),
    ("teamsAndChannels:k1i8l94au", "channel-name-link"),
    ("teamsAndChannels:k65hc6wcd", "channel-name-start"),
    ("teamsAndChannels:kvvs0wwn", "channel-name-end"),
];

static MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| MESSAGES.iter().copied().collect());

struct Active {
    localizer: Arc<Localizer>,
    locale: String,
}

/// The language of each backend instance: one account's choice never
/// reaches another's texts. (`MAP` above and the English fallback below are
/// immutable tables, shared.)
static ACTIVE: Scoped<RwLock<Option<Active>>> = Scoped::new(|| RwLock::new(None));

fn localizer_for(locale: &str) -> Localizer {
    Localizer::with_sources(locale, SOURCES)
}

fn current() -> Arc<Localizer> {
    static ENGLISH: LazyLock<Arc<Localizer>> = LazyLock::new(|| Arc::new(localizer_for("en")));
    match ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        Some(a) => a.localizer.clone(),
        None => ENGLISH.clone(),
    }
}

/// Sets the app language from a tag such as `de`, `de-DE` or `en_GB`. A
/// language without texts reads in English; its tag still decides how lists
/// are joined. An empty tag is English.
pub fn install(locale: &str) {
    let locale = normalise(locale);
    let localizer = Arc::new(localizer_for(&locale));
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Active { localizer, locale });
}

fn normalise(locale: &str) -> String {
    locale.trim().replace('_', "-").to_lowercase()
}

/// The active language tag as installed (`de-de`); empty in the default
/// English.
pub fn locale() -> String {
    match ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        Some(a) => a.locale.clone(),
        None => String::new(),
    }
}

/// `items` as one list in `locale`'s words, with CLDR's list patterns: "A and
/// B", "A, B, and C" in en-us, "A und B", "A, B und C" in de-de, "A、B、C" in
/// ja-jp. An empty locale is en-us.
pub fn list_and(items: &[String], locale: &str) -> String {
    use icu_list::{ListFormatter, options::ListFormatterOptions};
    let tag = if locale.is_empty() { "en-us" } else { locale };
    let loc = icu_locale_core::Locale::try_from_str(tag)
        .unwrap_or_else(|_| icu_locale_core::Locale::try_from_str("en-us").expect("en-us"));
    match ListFormatter::try_new_and((&loc).into(), ListFormatterOptions::default()) {
        // Newer CLDR joins Hebrew's "ו" with a non-breaking hyphen; a plain
        // one reads the same and every terminal font has it.
        Ok(f) => f.format_to_string(items.iter()).replace('\u{2011}', "-"),
        Err(_) => items.join(", "),
    }
}

/// The English source text.
pub fn english(text: &str) -> String {
    text.to_string()
}

fn lookup(l: &Localizer, key: &str, args: Option<&FluentArgs>) -> Option<String> {
    l.lookup(MAP.get(key)?, args)
}

/// The text of a message without a catalogue id, by its source text.
pub fn tr(source: &str) -> String {
    tr_in(&current(), source)
}

/// `source` with `%n` replaced by the count; no catalogue, so not localised.
pub fn tr_n(source: &str, n: i64) -> String {
    source.replace("%n", &n.to_string())
}

/// The text with catalogue id `id`; `source` when there is none.
pub fn tr_id(source: &str, id: &str) -> String {
    tr_id_in(&current(), source, id)
}

/// [`tr_id`] for a text with a count `n` (the Fluent variable `$n`), in the
/// plural form of the language.
pub fn tr_id_n(source: &str, id: &str, n: i64) -> String {
    tr_id_n_in(&current(), source, id, n)
}

/// Several counts, each with its name (`$hour`, `$min`...); `$total` is
/// their sum. Parts that are zero are left out by the message.
pub fn tr_id_counts(source: &str, id: &str, counts: &[(&str, i64)]) -> String {
    tr_id_counts_in(&current(), source, id, counts)
}

pub(crate) fn tr_in(l: &Localizer, source: &str) -> String {
    lookup(l, source, None).unwrap_or_else(|| source.to_string())
}

pub(crate) fn tr_id_in(l: &Localizer, source: &str, id: &str) -> String {
    lookup(l, id, None).unwrap_or_else(|| source.to_string())
}

pub(crate) fn tr_id_n_in(l: &Localizer, source: &str, id: &str, n: i64) -> String {
    let mut args = FluentArgs::new();
    args.set("n", n);
    lookup(l, id, Some(&args)).unwrap_or_else(|| tr_n(source, n))
}

pub(crate) fn tr_id_counts_in(
    l: &Localizer,
    source: &str,
    id: &str,
    counts: &[(&str, i64)],
) -> String {
    let mut args = FluentArgs::new();
    for (name, n) in counts {
        args.set(*name, *n);
    }
    args.set("total", counts.iter().map(|(_, n)| n.abs()).sum::<i64>());
    lookup(l, id, Some(&args)).unwrap_or_else(|| {
        // No message: the source with its `{name}` parts filled in.
        counts.iter().fold(source.to_string(), |s, (name, n)| {
            s.replace(&format!("{{{name}}}"), &n.to_string())
        })
    })
}

/// Placeholders `%1`…`%9` filled with `args`, in one pass: an argument that
/// itself holds `%2` stays as it is.
pub fn fill(text: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(d) = chars.peek().and_then(|d| d.to_digit(10))
            && d >= 1
            && let Some(a) = args.get(d as usize - 1)
        {
            chars.next();
            out.push_str(a);
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Localizer {
        localizer_for("en")
    }

    fn de() -> Localizer {
        localizer_for("de-DE")
    }

    /// Message ids defined (at the start of a line) in a Fluent file.
    fn defined(source: &str) -> Vec<&str> {
        source
            .lines()
            .filter_map(|l| l.split_once(" =").map(|(id, _)| id))
            .filter(|id| id.chars().next().is_some_and(|c| c.is_ascii_lowercase()))
            .collect()
    }

    #[test]
    fn no_message_is_defined_twice() {
        // Fluent keeps the last of two messages with one id without a word.
        for (lang, src) in SOURCES {
            let mut ids = defined(src);
            ids.sort_unstable();
            let twice: Vec<_> = ids.windows(2).filter(|w| w[0] == w[1]).collect();
            assert!(twice.is_empty(), "{lang}: {twice:?}");
        }
    }

    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    #[test]
    fn the_map_is_sorted_and_every_message_exists_in_english() {
        assert!(MESSAGES.windows(2).all(|w| w[0].0 < w[1].0));
        let (en_src, de_src) = (SOURCES[0].1, SOURCES[1].1);
        let in_english = defined(en_src);
        for (key, message) in MESSAGES {
            // The protocol crate's own texts are shared.
            assert!(
                in_english.contains(message) || en().lookup(message, None).is_some(),
                "{key} -> {message}"
            );
        }
        // No message of ours without a catalogue id, none in German alone.
        for id in &in_english {
            assert!(MESSAGES.iter().any(|(_, m)| m == id), "unmapped: {id}");
        }
        for id in defined(de_src) {
            assert!(in_english.contains(&id), "German only: {id}");
        }
    }

    #[test]
    fn every_catalogue_id_in_the_code_is_mapped() {
        let id = regex::Regex::new(r#""([A-Za-z]+:k[a-z0-9_]+)""#).unwrap();
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut seen = 0;
        for f in files.iter().filter(|f| !f.ends_with("i18n.rs")) {
            for c in id.captures_iter(&std::fs::read_to_string(f).unwrap()) {
                seen += 1;
                assert!(MAP.contains_key(&c[1]), "{}: {}", f.display(), &c[1]);
            }
        }
        assert!(seen > 100, "{seen}");
    }

    #[test]
    fn a_text_without_a_message_reads_as_its_source() {
        assert_eq!(
            tr_id_in(&en(), "Some text", "messaging:kzzzzzzzz"),
            "Some text"
        );
        assert_eq!(tr_in(&de(), "Unmapped"), "Unmapped");
        assert_eq!(tr_id_n_in(&en(), "%n things", "x:k1", 3), "3 things");
        assert_eq!(
            tr_id_counts_in(&en(), "{a}h {b}m", "x:k1", &[("a", 2), ("b", 5)]),
            "2h 5m"
        );
    }

    #[test]
    fn german_texts_replace_english_ones() {
        assert_eq!(tr_id_in(&de(), "Just me", "messaging:kaie41xa2"), "Nur ich");
        assert_eq!(tr_in(&de(), "Busy"), "Beschäftigt");
        assert_eq!(tr_in(&en(), "Busy"), "Busy");
        // Shared with the protocol crate's file.
        assert_eq!(
            tr_id_in(&de(), "Unknown user", "messaging:kmddh5x4"),
            "Unbekannter Nutzer"
        );
        assert_eq!(
            fill(
                &tr_id_in(&de(), "%1 (You)", "messaging:kdq26mx1z"),
                &["Ann"]
            ),
            "Ann (Du)"
        );
    }

    #[test]
    fn a_language_without_texts_and_a_message_it_lacks_read_in_english() {
        let it = localizer_for("it-IT");
        assert_eq!(it.language(), "en");
        assert_eq!(tr_in(&it, "Busy"), "Busy");
        // Missing in one language only: its English text.
        let l = Localizer::with_sources("de", &[("en", "only-english = English\n")]);
        assert_eq!(l.tr("only-english"), "English");
    }

    #[test]
    fn counts_pick_the_plural_form_of_the_language() {
        let others = |l: &Localizer, n| tr_id_n_in(l, "", "messaging:k7xsi91tl_mf", n);
        assert_eq!(others(&en(), 1), "1 other");
        assert_eq!(others(&en(), 2), "2 others");
        assert_eq!(others(&de(), 1), "1 weitere Person");
        assert_eq!(others(&de(), 3), "3 weitere Personen");
        let history = |l: &Localizer, n| tr_id_n_in(l, "", "messaging:k792viyfy_mf", n);
        assert_eq!(
            fill(&history(&en(), 1), &["A", "B"]),
            "A added B to the chat and shared the history of the last day."
        );
        assert_eq!(
            fill(&history(&en(), 0), &["A", "B"]),
            "A added B to the chat and shared the whole chat history."
        );
        assert_eq!(
            fill(&history(&de(), 7), &["A", "B"]),
            "A hat B zum Chat hinzugefügt und den Verlauf der letzten 7 Tage geteilt."
        );
    }

    #[test]
    fn durations_drop_the_parts_that_are_zero() {
        let call = |l: &Localizer, h, m, s| {
            tr_id_counts_in(
                l,
                "",
                "messaging:k5gsf29bb_mf",
                &[("hour", h), ("min", m), ("sec", s)],
            )
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
        };
        assert_eq!(call(&en(), 1, 0, 5), "1h 5s");
        assert_eq!(call(&en(), 0, 0, 0), "0s");
        assert_eq!(call(&de(), 2, 30, 0), "2 Std. 30 Min.");
        let full = tr_id_counts_in(
            &de(),
            "",
            "framework:k33no5ehu_mf",
            &[("day", 0), ("hour", 1), ("min", 2), ("sec", 1)],
        );
        assert_eq!(
            full.split_whitespace().collect::<Vec<_>>().join(" "),
            "1 Stunde 2 Minuten 1 Sekunde"
        );
    }

    #[test]
    fn lists_are_joined_in_the_language() {
        let l = |v: &[&str]| {
            v.iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(list_and(&l(&["A", "B", "C"]), "de-de"), "A, B und C");
        assert_eq!(list_and(&l(&["A", "B", "C"]), ""), "A, B, and C");
        assert_eq!(list_and(&l(&["A"]), "de"), "A");
        assert_eq!(list_and(&[], "de"), "");
        // A tag that is none: English.
        assert_eq!(list_and(&l(&["A", "B"]), "not a tag"), "A and B");
    }

    #[test]
    fn the_language_tag_is_normalised_and_english_is_the_default() {
        assert_eq!(normalise(" de_DE "), "de-de");
        install("");
        assert_eq!(locale(), "");
        assert_eq!(tr("Busy"), "Busy");
    }

    #[test]
    fn fill_puts_arguments_in_once() {
        assert_eq!(fill("%2 %1 %3 %%", &["a", "%2"]), "%2 a %3 %%");
    }
}
