// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one thing the backend needs from TDLib: send a JSON request, receive
//! JSON objects. The real implementation loads `libtdjson` at run time
//! ([`crate::tdjson`]); tests use a scripted fake ([`crate::fake`]).

use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::Result;

/// One TDLib client (one account). Both calls may block; the backend calls
/// `receive` from a thread of its own only.
pub trait TdClient: Send + Sync {
    /// Queues a request (a JSON object with `@type`). Never blocks for long.
    fn send(&self, request: &str);

    /// The next answer or update of this client, `None` after `timeout`.
    fn receive(&self, timeout: Duration) -> Option<String>;
}

/// Makes a new client; called again when TDLib closed the previous one.
pub type TdFactory = Arc<dyn Fn() -> Result<Arc<dyn TdClient>> + Send + Sync>;
