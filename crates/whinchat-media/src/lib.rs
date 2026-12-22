//! The media process of voice and video calls, as a library (so that the tests, the fuzz targets
//! and the interface reach what the program does).
//!
//! The program, `whinchat-media`, holds the WebRTC engine and nothing else: no token, no key
//! store, no message, no file and no socket (the sandbox profile `media` allows none). The
//! interface captures and plays, owns every network socket, and talks to it over two pipes with
//! the protocol in [`proto`]. See `docs/calls-architecture.md`.
//!
//! - [`proto`]: commands, events, limits and their checks.
//! - [`frame`]: length-prefixed framing on the pipes.
//! - [`sdp`]: the validator for SDP and ICE candidates that runs before an engine sees them.
//! - [`engine`]: the sans-I/O engine trait; [`synthetic`]: the engine without devices and
//!   network, used by every test and by `--demo`.
//! - `audio`, `video` and `webrtc` (feature `webrtc`): Opus, VP8 and the real engine, str0m.
//! - [`server`]: the checked command loop around an engine.
//! - [`client`] (feature `client`): the interface's side.

#[cfg(feature = "webrtc")]
pub mod audio;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "webrtc")]
mod crypto;
pub mod engine;
pub mod frame;
pub mod proto;
pub mod sdp;
pub mod server;
pub mod synthetic;
#[cfg(feature = "webrtc")]
pub mod video;
#[cfg(feature = "webrtc")]
pub mod webrtc;

pub use engine::{Input, MediaEngine, NetInput};
pub use proto::{Command, Event, PROTOCOL_VERSION, SessionId};
pub use server::MediaServer;
pub use synthetic::SyntheticEngine;
#[cfg(feature = "webrtc")]
pub use webrtc::WebRtcEngine;
