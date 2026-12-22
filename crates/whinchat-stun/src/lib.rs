//! A small sans-IO STUN and TURN client.
//!
//! * [`msg`]: STUN messages (RFC 8489) and the TURN attributes of RFC 8656: strict parsing with
//!   hard bounds, building, `MESSAGE-INTEGRITY` (HMAC-SHA1) and `FINGERPRINT`, and the `ChannelData`
//!   framing, also for streams ([`msg::StreamDecoder`]).
//! * [`turn`]: the client state machine of a TURN allocation (long-term credentials, `Refresh`,
//!   `CreatePermission`, `ChannelBind`, `Send` and `Data` indications, `ChannelData`), plus the
//!   one-shot STUN `Binding` request.
//!
//! The crate owns **no socket and no clock**: the caller feeds it bytes and the current time, and
//! asks it for bytes to send, events and the next timeout. That is what lets the interface process
//! check every address against the network rules before a single byte moves
//! (`docs/calls-architecture.md`, "Sockets and the network pump").
//!
//! Credentials (the TURN user name and password) are never in a `Debug` output and never in an
//! error. A response that does not verify under the long-term key is dropped, not trusted.

pub mod msg;
#[cfg(any(test, feature = "test-server"))]
pub mod server;
pub mod turn;

pub use msg::{Attr, Builder, Class, Message, Method, ParseError, StreamDecoder, TxId};
pub use turn::{
    BindingError, Config, Event, Failure, Secret, Transport, TurnClient, binding_request,
    parse_binding_response,
};
