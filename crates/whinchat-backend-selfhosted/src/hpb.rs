// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls through the signaling server of Talk (the "high-performance backend").

use std::sync::Arc;

use whinchat_protocol::{CallKind, Error, ErrorKind, Result};

use crate::callwire::CallSettings;
use crate::client::{Inner, Session};

/// Whether group calls are offered.
pub const GROUP_CALLS: bool = false;

#[allow(
    clippy::unused_async,
    clippy::too_many_arguments,
    reason = "filled in below"
)]
pub async fn enter(
    _inner: &Arc<Inner>,
    _s: &Session,
    _token: &str,
    _kind: CallKind,
    _group: bool,
    _outgoing: bool,
    _settings: CallSettings,
) -> Result<()> {
    Err(Error::new(ErrorKind::Unsupported, "not yet"))
}
