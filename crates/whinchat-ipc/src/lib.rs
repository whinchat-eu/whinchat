//! Process isolation for backends.
//!
//! Every backend account can run in its own process (`whinchat-host`). This
//! crate holds what both sides need:
//!
//! - [`wire`]: the frames and messages and their codec (length-prefixed
//!   `postcard`, hard frame limit, total decoders).
//! - [`server`]: [`serve`] runs in the host and answers requests with a local
//!   `Backend`.
//! - [`client`]: [`RemoteBackend`] implements `Backend` over a connection and
//!   survives restarts of the process.
//! - [`supervisor`] (Unix): [`ProcessBackendFactory`] starts, watches and
//!   restarts the host processes behind a plain `BackendFactory`.
//!
//! - [`secrets`] (Unix): the secret broker. A host has no session bus; the
//!   interface serves its keyring requests over a socket of their own, for
//!   the keys of the host's own account only.
//! - [`decoder`] (Unix): the interface's handle on `whinchat-decoder`, the
//!   sandboxed process that decodes images, link previews and attachment
//!   headers.
//!
//! - [`plugin`] (Unix): the protocol and the supervising handle of
//!   `whinchat-plugin-host`, the sandboxed process of one EXPERIMENTAL plugin.
//!
//! See `docs/ipc.md` and `docs/sandbox.md`.

pub mod client;
#[cfg(unix)]
pub mod decoder;
#[cfg(unix)]
pub mod fd;
#[cfg(unix)]
pub mod plugin;
pub mod secrets;
pub mod server;
#[cfg(unix)]
pub mod supervisor;
pub mod testing;
pub mod wire;

pub use client::{BoxedStream, CloseReason, ConnectOptions, Duplex, Link, RemoteBackend};
pub use server::{ServeOptions, serve, serve_with};
#[cfg(unix)]
pub use supervisor::{
    HostSandbox, NoSandbox, ProcessBackendFactory, ProcessControl, ProcessState, Sandbox,
    SupervisorConfig,
};
pub use wire::{WIRE_VERSION, WireError};
