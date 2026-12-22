//! The parsers of `whinchat-decoder`, as a library so that the fuzz targets and the tests reach
//! them. The program itself is `main.rs`; it applies the sandbox before it reads a byte.

// Host names and file name suffixes are compared on purpose, in lower case.
#![allow(clippy::case_sensitive_file_extension_comparisons)]

#[cfg(unix)]
pub mod attachment;
#[cfg(unix)]
pub mod image_ops;
#[cfg(unix)]
pub mod ogg;
#[cfg(unix)]
pub mod page;
#[cfg(unix)]
pub mod png_filter;
#[cfg(unix)]
pub mod preview;
#[cfg(unix)]
pub mod qr;
#[cfg(unix)]
pub mod voice;
