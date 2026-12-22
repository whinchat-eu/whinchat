#![no_main]
//! The page cursor and the title search of `whinchat_protocol::paging`: any cursor text is a
//! page or `InvalidInput`, never a panic; a page is never longer than asked and its next cursor
//! moves forward; the title search keeps to its bound.
use libfuzzer_sys::fuzz_target;
use whinchat_protocol::{Conversation, ConversationId, ConversationKind, page_of, search_titles};

fn list(n: usize) -> Vec<Conversation> {
    (0..n)
        .map(|i| Conversation {
            id: ConversationId(format!("c{i}")),
            title: format!("Room {i} Ü"),
            kind: ConversationKind::Group,
            last_activity_ms: None,
            preview: None,
            muted: false,
            unread: 0,
        })
        .collect()
}

fuzz_target!(|data: &[u8]| {
    let Some((&n, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let limit = usize::from(n);
    let total = usize::from(n) * 3;
    if let Ok(page) = page_of(list(total), Some(&text), limit) {
        assert!(page.conversations.len() <= limit.clamp(1, whinchat_protocol::MAX_PAGE));
        if let Some(next) = &page.next {
            let at: usize = next.parse().expect("a cursor the module wrote");
            let start: usize = text.parse().expect("an accepted cursor is an offset");
            assert!(at > start && at < total);
        }
    }
    assert!(search_titles(list(total), &text, limit).len() <= limit.clamp(1, whinchat_protocol::MAX_PAGE));
});
