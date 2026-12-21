//! The translation worker and its client. See `docs/ai.md`.
//!
//! * [`proto`]: the frames on the worker's standard input and output.
//! * [`engine`]: the [`engine::Engine`] trait, the deterministic fake, and the program driver.
//! * [`worker`]: the request loop (also used by the tests with plain pipes).
//! * [`client`]: starts and talks to the worker process (the interface's side).

pub mod client;
pub mod engine;
pub mod proto;
pub mod worker;

pub use client::{Translate, TranslateError, Worker, WorkerConfig, default_exe};
pub use engine::{CommandEngine, Engine, EngineError, Fake, find_bergamot};
pub use proto::Refusal;
