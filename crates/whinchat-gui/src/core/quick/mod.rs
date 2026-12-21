//! Quick access: reply later, bookmarks, text snippets and the command palette.
//!
//! All of it is local. The lists are kept in an encrypted file (`store.rs`), nothing is
//! ever sent to a service, and nothing here changes the read state or any other data of an
//! account. `docs/quick-access.md` describes the features and what is stored.

pub mod data;
pub mod fuzzy;
pub mod registry;
pub mod snippet;
pub mod store;
pub mod when;

// The names other features and the tests use; not all of them are used in every build.
#[allow(unused_imports)]
pub use data::{Bookmark, Later, QuickData, Refused, Snippet};
#[allow(unused_imports)]
pub use registry::{CommandCtx, CommandRegistry, Entry, Hit, Outcome};
#[allow(unused_imports)]
pub use store::{QuickStore, Status};
