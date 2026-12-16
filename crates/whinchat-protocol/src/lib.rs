//! Backend-independent protocol layer.
//!
//! A service backend implements [`Backend`]; the interface only ever talks
//! to this trait and never to a concrete service.

pub mod backend;
pub mod error;
pub mod event;
pub mod i18n;
pub mod model;
pub mod privacy;
pub mod security;

pub use backend::{Backend, BackendFactory, BoxFuture, BoxStream, option};
pub use error::{Error, ErrorKind, Result};
pub use event::{ConnectionState, Event};
pub use model::{
    Account, AccountId, AccountKind, Capabilities, Conversation, ConversationId, ConversationKind,
    Message, MessageId, Presence, Sender, SignInMethod, SignInPrompt,
};
pub use privacy::{DataCategory, DataFlow, DataSheet, PrivacySettings, TrafficRecord};
pub use security::{
    EndToEndInfo, ProtectionLevel, SecurityInfo, SecurityPolicy, TransportInfo, Verification,
};
