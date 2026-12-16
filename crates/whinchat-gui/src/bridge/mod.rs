//! cxx-qt bridge: the `QObject` `App` for QML.
// The invokables must take `&self` (cxx-qt generates the QObject glue around them).
#![allow(
    clippy::doc_markdown,
    clippy::redundant_closure_for_method_calls,
    clippy::unused_self
)]
pub mod app;
