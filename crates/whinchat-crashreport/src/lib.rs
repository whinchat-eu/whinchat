//! Opt-in crash reports.
//!
//! The rules (see `docs/crash-reports.md`):
//!
//! * **Off by default, and then nothing is written.** A report is made only while the person
//!   has switched on "keep local crash reports" and no policy forbids it
//!   ([`Settings::crash_reports_allowed`]).
//! * **Local first.** A report is a small JSON file in the application's data folder (mode
//!   0600). Nothing leaves the machine by itself: there is no built-in server and no default
//!   address.
//! * **What is in it, and what never is** ([`model`]): the component, the kind of failure, the
//!   versions, the operating system's name and kernel, the sandbox state, the place of a panic
//!   (file and line, nothing else), a signal or exit code, a stack of function names, a short tail
//!   of the already scrubbed log, and counts and states. Never message text, names, addresses,
//!   tokens, keys, URLs with queries, or server host names (unless the person ticks "include
//!   host names" at review time).
//! * **Review before anything is sent** ([`model::Payload`]): the bytes the review shows are
//!   the bytes that are sent, in one `POST` ([`upload`]), only after an explicit click, to an
//!   `https` address the person configured.
//!
//! This crate has no GUI and no knowledge of the application's state: the application hands in
//! what it knows ([`Environment`], [`Context`]).

pub mod config;
pub mod marker;
pub mod model;
pub mod recorder;
pub mod ring;
pub mod scrub;
pub mod store;
pub mod time;
pub mod upload;

pub use config::{Settings, UrlError, validate_upload_url};
pub use model::{Context, Environment, Event, EventKind, Field, Payload, Report, Selection};
pub use recorder::Recorder;
pub use ring::LogRing;
pub use store::{Meta, Store};
