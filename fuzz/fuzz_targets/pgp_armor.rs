#![no_main]
//! The detector of OpenPGP messages in chat text: any text must give blocks inside the
//! text, on character boundaries, at most the cap, each in canonical form; and the canonical
//! form read again is the same block.
use libfuzzer_sys::fuzz_target;
use whinchat_pgp::armor::{self, Armor};

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    let blocks = armor::find(text);
    assert!(blocks.len() <= armor::MAX_BLOCKS);
    let mut end = 0;
    for b in &blocks {
        assert!(b.range.start >= end && b.range.start <= b.range.end && b.range.end <= text.len());
        assert!(text.is_char_boundary(b.range.start) && text.is_char_boundary(b.range.end));
        end = b.range.end;
        if let Armor::Text(canonical) = &b.armor {
            assert!(canonical.len() <= armor::MAX_BLOCK + 1024);
            let again = armor::find(canonical);
            assert_eq!(again.len(), 1, "the canonical form is one block");
            assert_eq!(&again[0].armor, &b.armor, "and reads back the same");
        }
    }
});
