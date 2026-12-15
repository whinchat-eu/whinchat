//! Backend-independent protocol layer.
//!
//! A service backend implements [`Backend`]; the interface only ever talks
//! to this trait and never to a concrete service.

pub mod backend;
pub mod error;
pub mod event;
pub mod i18n;
pub mod model;

pub use backend::{Backend, BoxFuture, BoxStream};
pub use error::{Error, ErrorKind, Result};
pub use event::{ConnectionState, Event};
pub use model::{
    Account, AccountId, AccountKind, Conversation, ConversationId, ConversationKind, Message,
    MessageId, Presence, Sender, SignInMethod, SignInPrompt,
};
