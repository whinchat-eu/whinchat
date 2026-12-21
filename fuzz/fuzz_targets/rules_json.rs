#![no_main]
//! The rules file and the rule of the editor, as untrusted JSON: any bytes. Nothing may panic,
//! what is read stays within the bounds, what is written reads back the same, and evaluating
//! the rules on any text finishes (no pattern language, so no blow-up).
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::rules::{
    self, Candidate, MAX_CONDITIONS, MAX_RULES, MAX_VALUE_CHARS, MAX_VALUES, parse, parse_one,
};

fn check(list: &rules::Rules, data: &[u8]) {
    assert!(list.list.len() <= MAX_RULES);
    for r in &list.list {
        assert!(!r.conditions.is_empty() && r.conditions.len() <= MAX_CONDITIONS);
        for c in &r.conditions {
            assert!(!c.values.is_empty() && c.values.len() <= MAX_VALUES);
            assert!(c.values.iter().all(|v| v.chars().count() <= MAX_VALUE_CHARS));
        }
    }
    // A candidate made from the input itself: the first line is the sender, the rest the text.
    let text = String::from_utf8_lossy(data);
    let (sender, body) = text.split_once('\n').unwrap_or(("", &text));
    let cand = Candidate {
        account: "corp:p1".into(),
        sender: sender.into(),
        sender_id: sender.into(),
        conversation: "c1".into(),
        title: sender.into(),
        text: body.into(),
    };
    let _ = list.evaluate(&cand);
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(parsed) = parse(text) {
            check(&parsed.rules, data);
            // The written form reads back as the same rules, without a warning.
            let again = parse(&parsed.rules.to_value().to_string()).expect("written rules read");
            assert_eq!(again.rules, parsed.rules);
            assert!(again.warnings.is_empty());
        }
        if let Ok(rule) = parse_one(text) {
            let one = rules::Rules { list: vec![rule] };
            check(&one, data);
        }
    }
});
