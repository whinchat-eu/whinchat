//! The hub's side of single sign-on in the browser (Matrix) and of spaces.
//!
//! The sign-in listens on `127.0.0.1` here, in the interface process (the
//! backend's sandbox has no listening sockets): the homeserver's page ends by
//! sending the browser to the loopback address, the listener takes the one
//! request and the address goes to the backend, which signs in with the token
//! in it. The token is never logged or put into the state.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::{Backend, ConversationId, ErrorKind, option};

use super::{Busy, Fresh, Inner};
use crate::core::sso::{Failure, Loopback};
use crate::core::state::State;
use crate::core::store;
use crate::core::{SpaceCommand, SsoCommand};

/// How long the person has to finish in the browser.
pub(super) const SSO_TIMEOUT: Duration = Duration::from_secs(300);
/// The most rooms a space's list shows.
const ROOM_LIMIT: usize = 500;

impl Inner {
    pub(super) fn sso_command(self: &Arc<Self>, c: SsoCommand) {
        match c {
            SsoCommand::Discover { backend, server } => self.discover_sso(&backend, &server),
            SsoCommand::Begin {
                backend,
                server,
                provider,
            } => self.begin_sso_sign_in(&backend, &server, provider),
        }
    }

    pub(super) fn spaces_command(self: &Arc<Self>, c: SpaceCommand) {
        match c {
            SpaceCommand::Select { account, space } => {
                self.update(|s| s.space_select(&account, &space));
            }
            SpaceCommand::LoadRooms { account, space } => self.load_space_rooms(&account, &space),
            SpaceCommand::CloseRooms => self.update(State::space_rooms_close),
            SpaceCommand::Join { account, room } => self.join_space_room(&account, &room),
        }
    }

    // ---- single sign-on ----

    /// Asks the server what it offers, with an instance that is thrown away.
    fn discover_sso(self: &Arc<Self>, backend: &str, server: &str) {
        let server = server.trim().to_string();
        let factory = self.factory(backend);
        let (Some(factory), false) = (factory, server.is_empty()) else {
            self.update(|s| s.sso_begin(""));
            return;
        };
        let seq = self.update(|s| s.sso_begin(&server));
        let mut options = BTreeMap::new();
        options.insert(option::SERVER.to_string(), server);
        option::set_policy(&mut options, &self.read(|s| s.policy_for(false)));
        let profile = format!("probe-{}", store::random_hex(12));
        let inner = self.clone();
        self.spawn(async move {
            let instance: Arc<dyn Backend> = match factory.create_with(&profile, &options) {
                Ok(i) => i,
                Err(e) => return inner.update(|s| s.sso_known(seq, false, Err(e.kind()))),
            };
            // Behind IPC the answer is empty until the process has connected.
            if let Err(e) = instance.refresh_capabilities().await {
                return inner.update(|s| s.sso_known(seq, false, Err(e.kind())));
            }
            let usable = instance.capabilities().sso_sign_in;
            let result = if usable {
                instance.sso_options().await.map_err(|e| e.kind())
            } else {
                Ok(whinchat_protocol::SsoOptions::default())
            };
            inner.update(|s| s.sso_known(seq, usable, result));
        });
    }

    fn begin_sso_sign_in(self: &Arc<Self>, backend: &str, server: &str, provider: String) {
        let Some(fresh) = self.fresh_instance(backend, server) else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            // Behind IPC the capabilities are empty until the process has connected.
            let kind = match fresh.instance.refresh_capabilities().await {
                Err(e) => Some(e.kind()),
                Ok(()) if !fresh.instance.capabilities().sso_sign_in => {
                    Some(ErrorKind::Unsupported)
                }
                Ok(()) => None,
            };
            if let Some(kind) = kind {
                return inner.sign_in_failed(&fresh, kind).await;
            }
            inner.run_sso(fresh, provider, SSO_TIMEOUT).await;
        });
        super::lock(&self.tasks).sign_in = Some(handle);
    }

    /// The whole single sign-on: listen, start at the backend, wait for the
    /// browser, finish at the backend. Dropping this future (the person
    /// cancels) closes the listener.
    pub(super) async fn run_sso(
        self: &Arc<Self>,
        fresh: Arc<Fresh>,
        provider: String,
        timeout: Duration,
    ) {
        let Ok(listener) = Loopback::bind().await else {
            return self.sign_in_failed(&fresh, ErrorKind::Network).await;
        };
        let redirect = listener.redirect_url();
        let begun = {
            let _busy = Busy::new(self);
            let provider = (!provider.is_empty()).then_some(provider.as_str());
            fresh.instance.begin_sso_sign_in(provider, &redirect).await
        };
        let prompt = match begun {
            Ok(p) => p,
            Err(e) => return self.sign_in_failed(&fresh, e.kind()).await,
        };
        // The page opens in the system browser; the interface shows it as a link as well.
        self.update(|s| s.sign_in_prompt(false, &prompt.url, None));
        let address = match listener.wait(timeout).await {
            Ok(a) => a,
            Err(f) => {
                let kind = match f {
                    Failure::Timeout => ErrorKind::SignInExpired,
                    Failure::Denied => ErrorKind::SignInDeclined,
                    Failure::Broken => ErrorKind::Network,
                };
                return self.sign_in_failed(&fresh, kind).await;
            }
        };
        let done = {
            let _busy = Busy::new(self);
            fresh
                .instance
                .complete_sign_in(&prompt, Some(&address))
                .await
        };
        self.finish_sign_in(&fresh, done).await;
    }

    // ---- spaces ----

    /// Reads the spaces of an account (called after its conversations loaded).
    pub(super) async fn reload_spaces(&self, key: &str) {
        let usable =
            self.read(|s| s.account_usable(key) && s.caps_of(key).is_some_and(|c| c.spaces));
        let (Some(instance), Some(account), true) =
            (self.instance(key), self.read(|s| s.account_of(key)), usable)
        else {
            return;
        };
        // A failure leaves the list as it was: spaces are an extra.
        if let Ok(list) = instance.list_spaces(&account).await {
            self.update(|s| s.spaces_set(key, list));
        }
    }

    fn load_space_rooms(self: &Arc<Self>, key: &str, space: &str) {
        let usable =
            self.read(|s| s.account_usable(key) && s.caps_of(key).is_some_and(|c| c.spaces));
        let seq = self.update(|s| s.space_rooms_begin(key, space));
        let (Some(instance), Some(account), true) =
            (self.instance(key), self.read(|s| s.account_of(key)), usable)
        else {
            return self.update(|s| s.space_rooms_loaded(seq, Err(ErrorKind::Unsupported)));
        };
        let (inner, space) = (self.clone(), ConversationId(space.to_string()));
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            let result = instance
                .space_hierarchy(&account, &space, ROOM_LIMIT)
                .await
                .map_err(|e| e.kind());
            inner.update(|s| s.space_rooms_loaded(seq, result));
        });
    }

    fn join_space_room(self: &Arc<Self>, key: &str, room: &str) {
        let usable =
            self.read(|s| s.account_usable(key) && s.caps_of(key).is_some_and(|c| c.spaces));
        let (Some(instance), Some(account), true) =
            (self.instance(key), self.read(|s| s.account_of(key)), usable)
        else {
            return;
        };
        if !self.update(|s| s.space_join_begin(room)) {
            return;
        }
        let via = self.read(|s| s.space_room_via(room));
        let (inner, key, room) = (self.clone(), key.to_string(), room.to_string());
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            let target = ConversationId(room.clone());
            let result = instance
                .join_space_room(&account, &target, &via)
                .await
                .map_err(|e| e.kind());
            let ok = result.is_ok();
            inner.update(|s| s.space_join_done(&room, result));
            if ok {
                // The room is in the list now, and the space may list it as joined.
                inner.reload_conversations(&key).await;
            }
        });
    }
}
