#![no_main]
//! Text snippets: the template as any text (the first line is the template, the rest is the
//! name of the other person and the abbreviation), the placeholder reader, the checks, and the
//! import file as any bytes. The expansion never exceeds its bound, a literal brace pair stays
//! literal, what the import reads passes the checks, and an export reads back the same.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::quick::snippet::{self, Context, MAX_OUTPUT_BYTES};

fuzz_target!(|data: &[u8]| {
    let Some(s) = whinchat_fuzz::text(data) else {
        return;
    };
    let (template, rest) = whinchat_fuzz::split2(s);
    let ctx = Context::at(i64::from(data.len() as u32) * 86_400_007, 3600, rest, template);
    let out = snippet::expand(template, &ctx);
    assert!(out.len() <= MAX_OUTPUT_BYTES);
    let _ = snippet::placeholders(template);
    // Nothing the name can hold may start a placeholder of its own: the values never
    // contain a brace that was not in the template.
    if !template.contains('{') && !template.contains('}') {
        assert_eq!(out, template.chars().take(out.chars().count()).collect::<String>());
    }
    let abbr = snippet::check_abbr(rest).unwrap_or_default();
    assert_eq!(snippet::check_abbr(&abbr).as_deref(), Ok(abbr.as_str()));
    if let Ok(name) = snippet::check(rest, template) {
        let items = vec![(name, abbr, template.to_string())];
        let file = snippet::export(&items);
        let (back, bad) = snippet::parse_import(&file).expect("an export reads");
        assert_eq!((back, bad), (items, 0));
    }
    if let Some((items, _bad)) = snippet::parse_import(s) {
        assert!(items.len() <= snippet::MAX_IMPORT_ITEMS);
        for (n, a, t) in &items {
            assert!(snippet::check(n, t).is_ok());
            assert!(snippet::check_abbr(a).is_ok_and(|x| x == *a));
        }
    }
});
