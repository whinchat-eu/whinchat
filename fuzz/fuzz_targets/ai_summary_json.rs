#![no_main]
//! The answer of a local model server (`summary::parse_response`) and the request that is
//! built from messages (`summary::prepare`). The answer is plain text: no control characters
//! but line breaks and tabs, within the cap. The request is valid JSON of the fixed shape, its
//! user text holds exactly one `<message ...>` pair per counted message (a message cannot
//! close its own quote), and the counts and limits hold.
use libfuzzer_sys::fuzz_target;
use whinchat_ai::local::Endpoint;
use whinchat_ai::summary::{
    Item, MAX_MESSAGES, MAX_PROMPT_CHARS, MAX_SUMMARY_CHARS, SYSTEM, parse_response, prepare,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = parse_response(data) {
        assert!(text.chars().count() <= MAX_SUMMARY_CHARS);
        assert!(!text.chars().any(|c| c.is_control() && c != '\n' && c != '\t'));
        assert!(!text.trim().is_empty());
    }
    // The same bytes as chat messages: split on NUL into sender/text pairs.
    let s = String::from_utf8_lossy(data);
    let parts: Vec<&str> = s.split('\0').collect();
    let items: Vec<Item> = parts
        .chunks(2)
        .map(|c| Item {
            sender: c[0].to_string(),
            text: c.get(1).copied().unwrap_or("").to_string(),
        })
        .collect();
    let e = Endpoint::parse("http://127.0.0.1:8080", false).unwrap();
    if let Ok(p) = prepare(&e, "", &items) {
        assert!(p.messages >= 1 && p.messages <= MAX_MESSAGES && p.chars <= MAX_PROMPT_CHARS);
        let v: serde_json::Value = serde_json::from_slice(&p.body).expect("the body is JSON");
        assert_eq!(v["messages"][0]["content"], SYSTEM);
        let user = v["messages"][1]["content"].as_str().unwrap();
        assert_eq!(user.matches("<message from=\"").count(), p.messages);
        assert_eq!(user.matches("</message>").count(), p.messages);
        assert_eq!(v["stream"], false);
    }
});
