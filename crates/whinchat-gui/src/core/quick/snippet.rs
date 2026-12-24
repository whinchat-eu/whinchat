//! Text snippets: named texts with placeholders, expanded locally. A snippet may carry an
//! abbreviation (a short word without spaces) that finds it first in the picker.
//!
//! The expansion is a pure function of the template and a context; it reads untrusted
//! text (an imported file), so it never panics, never recurses and bounds its output.
//!
//! - `{date}` the day as `YYYY-MM-DD`, `{time}` the time as `HH:MM` (local time),
//!   `{name}` the name of the conversation (the partner of a direct chat), `{me}` the
//!   name of the account the message goes from.
//! - `{{` is a literal `{` and `}}` a literal `}`.
//! - Anything else stays as it was typed: an unknown name (`{foo}`), an unterminated
//!   brace (`{date`), a lone `}`. Braces do not nest: in `{a{date}}` the first `{` is
//!   plain text and `{date}` is expanded.
//! - The values of the context lose control characters and are cut to
//!   [`MAX_VALUE_CHARS`]; the result is cut to [`MAX_OUTPUT_BYTES`] at a character boundary.
//!   Values are inserted as they are and never expanded again.

use serde_json::{Value, json};

/// The longest template (bytes) a snippet may have.
pub const MAX_TEMPLATE_BYTES: usize = 4096;
/// A value of the context is cut to this many characters.
pub const MAX_VALUE_CHARS: usize = 120;
/// The expanded text is cut to this many bytes.
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024;
/// The longest placeholder name that is looked at.
const MAX_NAME: usize = 8;

/// What the placeholders stand for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    pub date: String,
    pub time: String,
    pub name: String,
    pub me: String,
}

impl Context {
    /// The context for a moment, in a zone `offset_secs` ahead of UTC.
    pub fn at(now_ms: i64, offset_secs: i32, name: &str, me: &str) -> Self {
        let local = now_ms.div_euclid(1000) + i64::from(offset_secs);
        let days = local.div_euclid(86_400);
        let secs = local.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        Self {
            date: format!("{y:04}-{m:02}-{d:02}"),
            time: format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60),
            name: clean(name),
            me: clean(me),
        }
    }
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Control characters and the ones that reorder or hide text.
fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if is_unsafe(c) { ' ' } else { c })
        .take(MAX_VALUE_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn push_bounded(out: &mut String, s: &str) -> bool {
    if out.len() + s.len() > MAX_OUTPUT_BYTES {
        let mut room = MAX_OUTPUT_BYTES - out.len();
        while room > 0 && !s.is_char_boundary(room) {
            room -= 1;
        }
        out.push_str(&s[..room]);
        return false;
    }
    out.push_str(s);
    true
}

/// Expands `template`. Always returns text.
pub fn expand(template: &str, ctx: &Context) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut buf = [0u8; 4];
    while i < chars.len() {
        let c = chars[i];
        let step = match c {
            '{' if chars.get(i + 1) == Some(&'{') => Some(("{", 2)),
            '}' if chars.get(i + 1) == Some(&'}') => Some(("}", 2)),
            '{' => {
                // The name runs to the closing brace; a brace or a long run ends the look.
                let end = chars[i + 1..]
                    .iter()
                    .take(MAX_NAME + 1)
                    .position(|c| *c == '}');
                end.and_then(|n| {
                    let name: String = chars[i + 1..i + 1 + n].iter().collect();
                    let value = match name.as_str() {
                        "date" => &ctx.date,
                        "time" => &ctx.time,
                        "name" => &ctx.name,
                        "me" => &ctx.me,
                        _ => return None,
                    };
                    Some((value.as_str(), n + 2))
                })
            }
            _ => None,
        };
        let (text, used) = step.unwrap_or_else(|| (c.encode_utf8(&mut buf) as &str, 1));
        if !push_bounded(&mut out, text) {
            break;
        }
        i += used;
    }
    out
}

/// The placeholders a template uses, in order of appearance and without repeats
/// (for the editor's hint; it follows the same rules as [`expand`]).
#[allow(dead_code)] // for the editor's hint
pub fn placeholders(template: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for (name, label) in [
        ("{date}", "date"),
        ("{time}", "time"),
        ("{name}", "name"),
        ("{me}", "me"),
    ] {
        // `{{date}}` is a literal; whatever sits in front of the brace must not be a brace.
        let mut from = 0;
        while let Some(at) = template[from..].find(name) {
            let at = from + at;
            let open_run = template[..at]
                .chars()
                .rev()
                .take_while(|c| *c == '{')
                .count();
            if open_run % 2 == 0 {
                found.push((at, label));
                break;
            }
            from = at + 1;
        }
    }
    found.sort_unstable();
    found.into_iter().map(|(_, l)| l).collect()
}

/// A name or text of a snippet failed a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    EmptyName,
    LongName,
    ControlInName,
    EmptyText,
    LongText,
    /// The abbreviation is too long or holds a space or a control character.
    BadAbbr,
}

pub const MAX_NAME_CHARS: usize = 64;
/// The longest abbreviation (characters).
pub const MAX_ABBR_CHARS: usize = 16;

/// Checks a snippet; returns the trimmed name.
pub fn check(name: &str, text: &str) -> Result<String, Problem> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Problem::EmptyName);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Problem::LongName);
    }
    if name.chars().any(char::is_control) {
        return Err(Problem::ControlInName);
    }
    if text.trim().is_empty() {
        return Err(Problem::EmptyText);
    }
    if text.len() > MAX_TEMPLATE_BYTES {
        return Err(Problem::LongText);
    }
    Ok(name.to_string())
}

/// Checks an abbreviation; returns it trimmed and without a leading `/` (the picker shows one
/// in front of it). Empty is allowed (a snippet without one).
pub fn check_abbr(abbr: &str) -> Result<String, Problem> {
    let abbr = abbr.trim().trim_start_matches('/');
    if abbr.chars().count() > MAX_ABBR_CHARS
        || abbr.chars().any(|c| c.is_whitespace() || is_unsafe(c))
    {
        return Err(Problem::BadAbbr);
    }
    Ok(abbr.to_string())
}

/// The largest import file (bytes).
pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;
/// The most snippets one import file may carry.
pub const MAX_IMPORT_ITEMS: usize = 500;
const FORMAT: &str = "whinchat-snippets";

/// A snippet of the export file: name, abbreviation (`""` for none) and text.
pub type Item = (String, String, String);

/// Snippets `(name, abbreviation, text)` as the export file: plain JSON for the person to
/// keep or share. An empty abbreviation is left out, so a file without any reads in builds
/// that do not know the field.
pub fn export(items: &[Item]) -> String {
    let list: Vec<Value> = items
        .iter()
        .map(|(n, a, t)| {
            if a.is_empty() {
                json!({"name": n, "text": t})
            } else {
                json!({"name": n, "abbr": a, "text": t})
            }
        })
        .collect();
    serde_json::to_string_pretty(&json!({"format": FORMAT, "version": 1, "snippets": list}))
        .unwrap_or_default()
}

/// Reads an export file as `(name, abbreviation, text)`. Entries that do not pass [`check`]
/// are left out and counted; an abbreviation that is missing or does not pass
/// [`check_abbr`] is empty. `None` for a file that is not a snippet file at all.
pub fn parse_import(text: &str) -> Option<(Vec<Item>, usize)> {
    if text.len() > MAX_IMPORT_BYTES {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return None;
    }
    let list = v.get("snippets")?.as_array()?;
    let mut good = Vec::new();
    let mut bad = 0;
    for (n, item) in list.iter().enumerate() {
        if n >= MAX_IMPORT_ITEMS {
            bad += list.len() - n;
            break;
        }
        let pair = item
            .get("name")
            .and_then(Value::as_str)
            .zip(item.get("text").and_then(Value::as_str))
            .and_then(|(n, t)| check(n, t).ok().map(|n| (n, t.to_string())))
            .map(|(n, t)| {
                let abbr = item.get("abbr").and_then(Value::as_str).unwrap_or("");
                (n, check_abbr(abbr).unwrap_or_default(), t)
            });
        match pair {
            Some(p) => good.push(p),
            None => bad += 1,
        }
    }
    Some((good, bad))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context {
        Context {
            date: "2026-12-21".into(),
            time: "09:05".into(),
            name: "Alex Example".into(),
            me: "Sam".into(),
        }
    }

    #[test]
    fn placeholders_are_expanded() {
        assert_eq!(
            expand("Hi {name}, it is {time} on {date}. {me}", &ctx()),
            "Hi Alex Example, it is 09:05 on 2026-12-21. Sam"
        );
        assert_eq!(expand("", &ctx()), "");
        assert_eq!(expand("no placeholders", &ctx()), "no placeholders");
    }

    #[test]
    fn doubled_braces_are_literal() {
        assert_eq!(expand("{{date}}", &ctx()), "{date}");
        assert_eq!(expand("{{{date}}}", &ctx()), "{2026-12-21}");
        assert_eq!(expand("a {{ b }} c", &ctx()), "a { b } c");
        assert_eq!(expand("}}{{", &ctx()), "}{");
    }

    #[test]
    fn unknown_and_unterminated_stay_as_typed() {
        assert_eq!(
            expand("{foo} {Date} { date }", &ctx()),
            "{foo} {Date} { date }"
        );
        assert_eq!(expand("{date", &ctx()), "{date");
        assert_eq!(expand("{", &ctx()), "{");
        assert_eq!(expand("}", &ctx()), "}");
        assert_eq!(expand("{}", &ctx()), "{}");
        assert_eq!(expand("a } b", &ctx()), "a } b");
        assert_eq!(expand("{date{time}", &ctx()), "{date09:05");
    }

    #[test]
    fn braces_do_not_nest() {
        assert_eq!(expand("{a{date}}", &ctx()), "{a2026-12-21}");
        assert_eq!(expand("{{name}}", &ctx()), "{name}");
        assert_eq!(expand("{ {me} }", &ctx()), "{ Sam }");
        // A value that looks like a placeholder is not expanded again.
        let mut c = ctx();
        c.name = "{me}".into();
        assert_eq!(expand("{name}", &c), "{me}");
    }

    #[test]
    fn unicode_is_kept() {
        let mut c = ctx();
        c.name = "Zoë Müller 日本".into();
        assert_eq!(
            expand("Grüße, {name} 😀 {{ö}}", &c),
            "Grüße, Zoë Müller 日本 😀 {ö}"
        );
        assert_eq!(expand("{日本}", &c), "{日本}");
        assert_eq!(expand("😀{", &c), "😀{");
    }

    #[test]
    fn huge_input_is_bounded() {
        let mut c = ctx();
        c.name = "x".repeat(10_000);
        let big = "{name}".repeat(100_000);
        let out = expand(&big, &c);
        assert!(out.len() <= MAX_OUTPUT_BYTES);
        assert!(out.starts_with(&"x".repeat(MAX_VALUE_CHARS)));
        // A cut inside a multi-byte character goes back to the boundary.
        let wide = "é".repeat(MAX_OUTPUT_BYTES);
        let out = expand(&wide, &c);
        assert!(out.len() <= MAX_OUTPUT_BYTES && out.chars().all(|ch| ch == 'é'));
        // Only opening braces, a long run without a closing one.
        let open = "{".repeat(50_000);
        assert_eq!(expand(&open, &c).len(), 50_000.min(MAX_OUTPUT_BYTES));
        let long_name = format!("{{{}}}", "a".repeat(10_000));
        assert_eq!(
            expand(&long_name, &c),
            long_name.chars().take(MAX_OUTPUT_BYTES).collect::<String>()
        );
    }

    #[test]
    fn values_lose_control_characters() {
        let c = Context::at(0, 0, "A\u{0}B\nC\u{202e}", "x\ry");
        assert!(!c.name.contains('\u{0}') && !c.name.contains('\n'));
        assert_eq!(c.me, "x y");
    }

    #[test]
    fn the_context_follows_the_clock_and_the_zone() {
        // 2026-12-21 23:30:00 UTC
        let ms = 1_797_895_800_000;
        let c = Context::at(ms, 0, "n", "m");
        assert_eq!((c.date.as_str(), c.time.as_str()), ("2026-12-21", "23:30"));
        let c = Context::at(ms, 2 * 3600, "n", "m");
        assert_eq!((c.date.as_str(), c.time.as_str()), ("2026-12-22", "01:30"));
        let c = Context::at(ms, -5 * 3600 - 1800, "n", "m");
        assert_eq!((c.date.as_str(), c.time.as_str()), ("2026-12-21", "18:00"));
        let c = Context::at(0, 0, "", "");
        assert_eq!((c.date.as_str(), c.time.as_str()), ("1970-01-01", "00:00"));
        // A leap day and before the epoch.
        let c = Context::at(1_709_208_000_000, 0, "", "");
        assert_eq!(c.date, "2024-02-29");
        let c = Context::at(-86_400_000, 0, "", "");
        assert_eq!(c.date, "1969-12-31");
    }

    #[test]
    fn placeholders_are_listed_in_order() {
        assert_eq!(placeholders("{time} {date} {time}"), ["time", "date"]);
        assert_eq!(placeholders("{{date}} {me}"), ["me"]);
        assert!(placeholders("{x}").is_empty());
    }

    #[test]
    fn a_snippet_is_checked() {
        assert_eq!(check(" Greeting ", "Hi").unwrap(), "Greeting");
        assert_eq!(check("", "Hi"), Err(Problem::EmptyName));
        assert_eq!(check("  ", "Hi"), Err(Problem::EmptyName));
        assert_eq!(check(&"n".repeat(65), "Hi"), Err(Problem::LongName));
        assert_eq!(check("a\nb", "Hi"), Err(Problem::ControlInName));
        assert_eq!(check("a", " \n"), Err(Problem::EmptyText));
        assert_eq!(
            check("a", &"t".repeat(MAX_TEMPLATE_BYTES + 1)),
            Err(Problem::LongText)
        );
        assert!(check("a", &"t".repeat(MAX_TEMPLATE_BYTES)).is_ok());
    }

    #[test]
    fn an_abbreviation_is_checked() {
        assert_eq!(check_abbr("").unwrap(), "");
        assert_eq!(check_abbr("  ").unwrap(), "");
        assert_eq!(check_abbr(" gr ").unwrap(), "gr");
        assert_eq!(check_abbr("grüße/1").unwrap(), "grüße/1");
        assert_eq!(check_abbr(" //gr").unwrap(), "gr");
        assert_eq!(check_abbr("/").unwrap(), "");
        assert_eq!(check_abbr(&"a".repeat(MAX_ABBR_CHARS)).unwrap().len(), 16);
        assert_eq!(
            check_abbr(&"ä".repeat(MAX_ABBR_CHARS + 1)),
            Err(Problem::BadAbbr)
        );
        for bad in [
            "a b",
            "a\tb",
            "a\u{0}",
            "a\u{202e}b",
            "a\u{200b}",
            "a\u{a0}b",
        ] {
            assert_eq!(check_abbr(bad), Err(Problem::BadAbbr), "{bad:?}");
        }
    }

    #[test]
    fn export_and_import_round_trip() {
        let items = vec![
            (
                "Greeting".to_string(),
                "gr".to_string(),
                "Hi {name},\nbest, {me}".to_string(),
            ),
            ("Ünï".to_string(), String::new(), "😀 {{x}}".to_string()),
        ];
        let text = export(&items);
        assert_eq!(text.matches("\"abbr\"").count(), 1, "{text}");
        let (back, bad) = parse_import(&text).unwrap();
        assert_eq!((back, bad), (items, 0));
    }

    #[test]
    fn an_old_export_and_a_bad_abbreviation_import_without_one() {
        // A file of a build without abbreviations.
        let (good, bad) = parse_import(
            r#"{"format":"whinchat-snippets","version":1,"snippets":[{"name":"Old","text":"t"}]}"#,
        )
        .unwrap();
        assert_eq!(
            (good, bad),
            (vec![("Old".into(), String::new(), "t".into())], 0)
        );
        // A bad abbreviation costs the abbreviation, not the snippet.
        let (good, bad) = parse_import(
            r#"{"format":"whinchat-snippets","snippets":[
                {"name":"a","abbr":"x y","text":"t"},{"name":"b","abbr":5,"text":"t"},
                {"name":"c","abbr":" ok ","text":"t"}]}"#,
        )
        .unwrap();
        let abbrs: Vec<&str> = good.iter().map(|(_, a, _)| a.as_str()).collect();
        assert_eq!((abbrs, bad), (vec!["", "", "ok"], 0));
    }

    #[test]
    fn hostile_imports_are_refused_or_trimmed() {
        assert!(parse_import("").is_none());
        assert!(parse_import("not json").is_none());
        assert!(parse_import("[]").is_none());
        assert!(parse_import(r#"{"format":"other","snippets":[]}"#).is_none());
        assert!(parse_import(r#"{"format":"whinchat-snippets"}"#).is_none());
        assert!(parse_import(r#"{"format":"whinchat-snippets","snippets":"x"}"#).is_none());
        let (good, bad) = parse_import(
            r#"{"format":"whinchat-snippets","snippets":[
                {"name":"ok","text":"fine"},{"name":"","text":"x"},{"name":"a"},
                {"name":5,"text":"x"},"str",null,{"name":"b\u0000","text":"x"}]}"#,
        )
        .unwrap();
        assert_eq!((good.len(), bad), (1, 6));
        let big = format!(
            "{{\"format\":\"{FORMAT}\",\"snippets\":[],\"pad\":\"{}\"}}",
            "x".repeat(MAX_IMPORT_BYTES)
        );
        assert!(parse_import(&big).is_none());
        let many: Vec<String> = (0..MAX_IMPORT_ITEMS + 10)
            .map(|i| format!("{{\"name\":\"n{i}\",\"text\":\"t\"}}"))
            .collect();
        let text = format!(
            "{{\"format\":\"{FORMAT}\",\"snippets\":[{}]}}",
            many.join(",")
        );
        let (good, bad) = parse_import(&text).unwrap();
        assert_eq!((good.len(), bad), (MAX_IMPORT_ITEMS, 10));
        // Deep nesting does not blow the stack (serde_json limits the depth).
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(parse_import(&deep).is_none());
    }
}
