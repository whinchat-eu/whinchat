#![no_main]
//! The contact book file (decrypted bytes): whatever they hold, reading never fails, a book that is
//! read can be written and read again unchanged, and listing and suggesting stay within limits.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::book::Book;
use whinchat_fuzz::suggest::suggestions;

fuzz_target!(|data: &[u8]| {
    let Some(book) = Book::from_slice(data) else { return };
    let again = Book::from_slice(&book.to_vec()).expect("a written book can be read");
    assert_eq!(again.contacts, book.contacts);
    let entries = book.directory(&[]);
    let found = suggestions(&entries, &book);
    assert!(found.len() <= 200);
});
