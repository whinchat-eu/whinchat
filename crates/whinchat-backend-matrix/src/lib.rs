// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backend for Matrix (backend id `matrix`) on matrix-rust-sdk.

mod backend;
mod client;
mod decode;
mod observe;
mod ops;
mod profile;
mod secret;
mod server;
mod sync;
mod verify;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use backend::{ID, MatrixBackend, MatrixFactory};
