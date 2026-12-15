//! The trait a service backend implements.

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;

use crate::error::Result;
use crate::event::Event;
use crate::model::{
    Account, AccountKind, Conversation, ConversationId, Message, Presence, SignInMethod,
    SignInPrompt,
};

/// A boxed future, so that `dyn Backend` works.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A boxed stream.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// Everything an interface needs from a messaging service. An interface
/// talks to this trait only, so a further backend needs no change there.
///
/// A backend works with one account at a time (`accounts` shows which).
/// Errors never contain credentials or tokens.
pub trait Backend: Send + Sync {
    /// Short stable name of the backend, for settings and logs.
    fn id(&self) -> &'static str;

    /// The accounts signed in on this device, the active one marked.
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

    /// Signs the active account out and removes its stored sign-in.
    fn sign_out(&self) -> BoxFuture<'_, Result<()>>;

    /// The most recent conversations, newest first.
    fn conversations(&self, limit: usize) -> BoxFuture<'_, Result<Vec<Conversation>>>;

    /// The latest messages of a conversation, oldest first.
    fn messages<'a>(
        &'a self,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>>;

    /// Sends a plain-text message.
    fn send_message<'a>(
        &'a self,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>>;

    /// The active account's availability.
    fn presence(&self) -> BoxFuture<'_, Result<Presence>>;

    /// Sets the active account's availability; `None` hands it back to the
    /// service (automatic).
    fn set_presence(&self, presence: Option<Presence>) -> BoxFuture<'_, Result<()>>;

    /// Starts the live connection and returns its events. The stream ends
    /// when the backend is dropped or signed out.
    fn events(&self) -> BoxFuture<'_, Result<BoxStream<'static, Event>>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Error, ErrorKind};
    use crate::model::AccountId;

    /// A backend that knows one account and nothing else.
    struct Fake;

    impl Backend for Fake {
        fn id(&self) -> &'static str {
            "fake"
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
        fn sign_out(&self) -> BoxFuture<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn conversations(&self, _: usize) -> BoxFuture<'_, Result<Vec<Conversation>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn messages<'a>(
            &'a self,
            _: &'a ConversationId,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<Message>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn send_message<'a>(
            &'a self,
            _: &'a ConversationId,
            _: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotFound, "no conversation")) })
        }
        fn presence(&self) -> BoxFuture<'_, Result<Presence>> {
            Box::pin(async { Ok(Presence::Unknown) })
        }
        fn set_presence(&self, _: Option<Presence>) -> BoxFuture<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn events(&self) -> BoxFuture<'_, Result<BoxStream<'static, Event>>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotSignedIn, "not signed in")) })
        }
    }

    #[tokio::test]
    async fn an_interface_can_hold_backends_as_trait_objects() {
        let backends: Vec<Box<dyn Backend>> = vec![Box::new(Fake)];
        let b = &backends[0];
        assert_eq!(b.id(), "fake");
        assert!(b.accounts().await.unwrap()[0].active);
        let c = ConversationId("c".into());
        assert_eq!(
            b.send_message(&c, "x").await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert!(b.events().await.err().unwrap().needs_sign_in());
    }
}
