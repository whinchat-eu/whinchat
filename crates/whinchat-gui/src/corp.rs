//! The factory of the corporate-messaging backend.
//!
//! shortcut: the backend still keeps one global sign-in, so every instance
//! it hands out is the same one and `profile` is not used; replace by the
//! backend's own factory when it exists, in `registry()` in `main.rs`.

use std::sync::Arc;

use whinchat_backend_corp::{CorpBackend, auth};
use whinchat_protocol::{Backend, BackendFactory, Result};

pub struct CorpFactory;

impl BackendFactory for CorpFactory {
    fn id(&self) -> &'static str {
        "corp"
    }

    fn create(&self, _profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(CorpBackend::new()))
    }

    fn profiles(&self) -> Vec<String> {
        if auth::has_credentials() {
            vec!["default".to_string()]
        } else {
            Vec::new()
        }
    }
}
