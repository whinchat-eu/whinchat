//! The trait a service backend implements.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use futures_core::Stream;

use crate::error::Result;
use crate::event::Event;
use crate::model::{
    Account, AccountId, AccountKind, Capabilities, Conversation, ConversationId, Message, Presence,
    SignInMethod, SignInPrompt,
};
use crate::privacy::{DataSheet, PrivacySettings};
use crate::security::{SecurityInfo, SecurityPolicy};

/// A boxed future, so that `dyn Backend` works.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A boxed stream.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// Everything an interface needs from a messaging service. An interface
/// talks to this trait only, so a further backend needs no change there.
///
/// One instance holds its own state (sign-in, caches, connections); several
/// instances of one backend can run side by side, each with one account.
/// Every call that concerns an account names it; a call for an account the
/// instance does not hold fails with `ErrorKind::NotFound`.
/// Errors never contain credentials or tokens.
///
/// Built so that a backend can later run as its own process behind IPC: every
/// type in a signature is `Serialize + Deserialize`, nothing is shared between
/// accounts (each instance has its own storage under its profile name: its own
/// keyring entries and data directory), and everything a backend reports on
/// its own goes through the `events` stream, never through callbacks or shared
/// state.
pub trait Backend: Send + Sync {
    /// Short stable name of the backend, for settings and logs.
    fn id(&self) -> &'static str;

    /// What this backend can do. An interface hides the rest.
    fn capabilities(&self) -> Capabilities;

    /// Which data goes to which host, by feature. Static.
    fn data_sheet(&self) -> DataSheet;

    /// The accounts signed in on this instance, the active one marked.
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>>;

    /// Starts a sign-in and tells what the person has to do.
    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>>;

    /// Finishes the sign-in `prompt` started. A device-code sign-in waits
    /// until the person is done; `response` is then `None`. A browser
    /// sign-in takes the address the browser ended on.
    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>>;

    /// Signs the account out and removes its stored sign-in.
    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>>;

    /// The most recent conversations, newest first, with their unread counts.
    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>>;

    /// The latest messages of a conversation, oldest first.
    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>>;

    /// Sends a plain-text message.
    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>>;

    /// Tells the service that the conversation was read up to now (sends a
    /// read receipt only when the account's privacy settings allow it).
    fn mark_read<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// The account's availability.
    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>>;

    /// Sets the account's availability; `None` hands it back to the service
    /// (automatic).
    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>>;

    /// Starts the live connection of the account and returns its events. The
    /// stream ends when the backend is dropped or the account signed out.
    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>>;

    /// The protection of the account's connection (`conversation` is `None`)
    /// or of one conversation, as negotiated now. Opens no connection of its
    /// own: before a connection exists, it answers with the transport that
    /// the next connection would be refused or allowed on, as far as known,
    /// or `ErrorKind::NotSignedIn`.
    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>>;

    /// Applies the person's privacy settings to the account. Takes effect
    /// for the next request; the default ignores them. Until they arrive a
    /// backend assumes the restrictive ones (no read receipts, no typing
    /// indicators, nothing sent to a third party), so an interface sends
    /// them before the first request that could carry such data.
    fn set_privacy<'a>(
        &'a self,
        _account: &'a AccountId,
        _settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// Applies the person's security policy to the account: a connection
    /// that breaks it is refused with `ErrorKind::InsecureConnection`.
    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Keys of the options of [`BackendFactory::create_with`].
pub mod option {
    use std::collections::BTreeMap;

    use crate::security::SecurityPolicy;

    /// The address of a self-hosted server, as the person typed it.
    pub const SERVER: &str = "server";
    /// `"true"`: connections without TLS are allowed.
    pub const ALLOW_UNPROTECTED: &str = "allow_unprotected";
    /// `"true"`: only post-quantum connections are allowed.
    pub const REQUIRE_QUANTUM_SAFE: &str = "require_quantum_safe";

    /// Puts `policy` into `options`.
    pub fn set_policy(options: &mut BTreeMap<String, String>, policy: &SecurityPolicy) {
        for (key, on) in [
            (ALLOW_UNPROTECTED, policy.allow_unprotected),
            (REQUIRE_QUANTUM_SAFE, policy.require_quantum_safe),
        ] {
            if on {
                options.insert(key.to_string(), "true".to_string());
            }
        }
    }

    /// The policy in `options`; what is not there is off.
    #[must_use]
    pub fn policy(options: &BTreeMap<String, String>) -> SecurityPolicy {
        let on = |key: &str| options.get(key).is_some_and(|v| v == "true");
        SecurityPolicy {
            allow_unprotected: on(ALLOW_UNPROTECTED),
            require_quantum_safe: on(REQUIRE_QUANTUM_SAFE),
        }
    }
}

/// Creates instances of one backend. The interface holds one instance per
/// account; `profile` names the instance's storage (stored sign-in, caches)
/// and is chosen by the interface.
pub trait BackendFactory: Send + Sync {
    /// The `id()` of the backends this factory creates.
    fn id(&self) -> &'static str;

    /// A new instance that stores its state under `profile`. Instances of
    /// different profiles share nothing.
    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>>;

    /// Like [`create`](Self::create), with options the person gave before the
    /// sign-in, under the keys of [`option`] (the address of a self-hosted
    /// server, the security policy that holds from the first connection on).
    /// The default ignores them.
    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        let _ = options;
        self.create(profile)
    }

    /// Removes everything stored for `profile`: its stored sign-in (keyring
    /// entry, tokens), config folder and caches. For a sign-in that failed or
    /// was cancelled, and for an account the person removed. A profile that has
    /// nothing stored is not an error. The default does nothing. Never removes
    /// the first account's profile (`""`): that is the person's own, older
    /// sign-in.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        let _ = profile;
        Ok(())
    }

    /// Profiles that already have stored state, so the interface can pick
    /// them up after a restart.
    fn profiles(&self) -> Vec<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Error, ErrorKind};
    use crate::model::AccountId;

    /// A backend that knows one account and nothing else.
    struct Fake;

    fn not_found<T>() -> Result<T> {
        Err(Error::new(ErrorKind::NotFound, "no conversation"))
    }

    impl Backend for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn data_sheet(&self) -> DataSheet {
            DataSheet {
                backend: "fake".into(),
                flows: Vec::new(),
            }
        }
        fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
            Box::pin(async {
                Ok(vec![Account {
                    id: AccountId("a1".into()),
                    display_name: "Test".into(),
                    kind: AccountKind::Personal,
                    active: true,
                }])
            })
        }
        fn begin_sign_in(
            &self,
            _: SignInMethod,
            _: AccountKind,
        ) -> BoxFuture<'_, Result<SignInPrompt>> {
            Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no sign-in")) })
        }
        fn complete_sign_in<'a>(
            &'a self,
            _: &'a SignInPrompt,
            _: Option<&'a str>,
        ) -> BoxFuture<'a, Result<Account>> {
            Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no sign-in")) })
        }
        fn sign_out<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn conversations<'a>(
            &'a self,
            _: &'a AccountId,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn messages<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a ConversationId,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<Message>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn send_message<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a ConversationId,
            _: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { not_found() })
        }
        fn presence<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
            Box::pin(async { Ok(Presence::Unknown) })
        }
        fn set_presence<'a>(
            &'a self,
            _: &'a AccountId,
            _: Option<Presence>,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn events<'a>(
            &'a self,
            _: &'a AccountId,
        ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotSignedIn, "not signed in")) })
        }
        fn security<'a>(
            &'a self,
            _: &'a AccountId,
            _: Option<&'a ConversationId>,
        ) -> BoxFuture<'a, Result<SecurityInfo>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotSignedIn, "not signed in")) })
        }
        fn set_security_policy<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a SecurityPolicy,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn an_interface_can_hold_backends_as_trait_objects() {
        let backends: Vec<Box<dyn Backend>> = vec![Box::new(Fake)];
        let b = &backends[0];
        assert_eq!(b.id(), "fake");
        assert_eq!(b.capabilities(), Capabilities::default());
        let me = b.accounts().await.unwrap().remove(0);
        assert!(me.active);
        let c = ConversationId("c".into());
        assert_eq!(
            b.send_message(&me.id, &c, "x").await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert!(b.events(&me.id).await.err().unwrap().needs_sign_in());
        assert!(b.mark_read(&me.id, &c).await.is_ok());
    }

    #[test]
    fn the_policy_options_round_trip() {
        for (allow_unprotected, require_quantum_safe) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let policy = SecurityPolicy {
                allow_unprotected,
                require_quantum_safe,
            };
            let mut options = BTreeMap::new();
            option::set_policy(&mut options, &policy);
            assert_eq!(option::policy(&options), policy);
        }
        assert_eq!(option::policy(&BTreeMap::new()), SecurityPolicy::default());
    }
}
