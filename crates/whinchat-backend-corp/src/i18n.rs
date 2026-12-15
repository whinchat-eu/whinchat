// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text lookup for the protocol layer.
//!
//! Placeholder: every string reads as its English source text. It keeps the
//! call sites of the code taken over from OST unchanged until the Fluent
//! based localisation replaces this module.

/// The active locale; empty means English.
pub fn locale() -> String {
    String::new()
}

/// `a`, `a and b`, `a, b, and c`.
pub fn list_and(items: &[String], _locale: &str) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [init @ .., last] => format!("{}, and {last}", init.join(", ")),
    }
}

/// The English source text.
pub fn english(text: &str) -> String {
    text.to_string()
}

/// `source` as it is.
pub fn tr(source: &str) -> String {
    source.to_string()
}

/// `source` with `%n` replaced by the count.
pub fn tr_n(source: &str, n: i64) -> String {
    source.replace("%n", &n.to_string())
}

/// `source`; `_id` is the key of the string in the original catalogue.
pub fn tr_id(source: &str, _id: &str) -> String {
    source.to_string()
}

/// [`tr_n`] with a catalogue key.
pub fn tr_id_n(source: &str, _id: &str, n: i64) -> String {
    tr_n(source, n)
}

/// Several counts, each with its name: `3 hour 5 min`.
pub fn tr_id_counts(_source: &str, _id: &str, counts: &[(&str, i64)]) -> String {
    counts
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(" ")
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
