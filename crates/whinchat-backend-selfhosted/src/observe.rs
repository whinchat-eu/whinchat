// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the TLS handshake of each new connection negotiated.
//!
//! [`ObserveLayer`] sits on reqwest's connector (`connector_layer`): it runs
//! each new connection inside [`whinchat_tls::observed`] and gets the
//! version and key-exchange group the real handshake settled on, before
//! hyper writes anything to the connection. A policy that requires a
//! post-quantum key exchange refuses the connection there (also when the
//! handshake was not seen: fail closed). The result is kept in the state as
//! the latest for the server's host and port. Behind a proxy the tunnel
//! carries the origin's TLS session, so that is what is seen (a proxy that
//! ends TLS itself is seen as the server: shortcut, the certificate's issuer
//! is not compared).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tower_layer::Layer;
use tower_service::Service;
use whinchat_tls::Handshake;

use crate::client::{State, lock};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A connection the policy refuses after its TLS handshake, or that
/// [`ObserveLayer::handshake_only`] ended on purpose.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// The key exchange is not post-quantum.
    NotQuantumSafe,
    /// The handshake was not seen, so the key exchange cannot be checked.
    Unseen,
    /// The connection was closed after its handshake, nothing was sent.
    HandshakeOnly,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotQuantumSafe => {
                "The connection to the server does not use post-quantum key exchange"
            }
            Self::Unseen => "The key exchange with the server could not be checked",
            Self::HandshakeOnly => "The connection ended after its TLS handshake",
        })
    }
}

impl std::error::Error for Refused {}

/// The [`Refused`] an error went down with, if it did.
pub fn refused<'a>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a Refused> {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if let Some(r) = err.downcast_ref::<Refused>() {
            return Some(r);
        }
        cur = err.source();
    }
    None
}

#[derive(Clone)]
pub struct ObserveLayer {
    state: Arc<Mutex<State>>,
    handshake_only: bool,
}

impl ObserveLayer {
    /// Checks and notes the handshake of each connection of `state`'s server.
    pub fn new(state: Arc<Mutex<State>>) -> Self {
        Self {
            state,
            handshake_only: false,
        }
    }

    /// Also ends every connection right after its handshake: the request
    /// that opened it fails with [`Refused::HandshakeOnly`], nothing was sent.
    pub fn handshake_only(state: Arc<Mutex<State>>) -> Self {
        Self {
            state,
            handshake_only: true,
        }
    }
}

impl<S> Layer<S> for ObserveLayer {
    type Service = ObserveService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ObserveService {
            inner,
            layer: self.clone(),
        }
    }
}

#[derive(Clone)]
pub struct ObserveService<S> {
    inner: S,
    layer: ObserveLayer,
}

/// The host and port of a printed connector request (`Unnameable(https://h:443/)`)
/// when it is an https one; `Ok(None)` for another scheme, an error when it
/// cannot be read (not vouched for).
fn https_target(printed: &str) -> Result<Option<(String, u16)>, Refused> {
    let url = printed
        .strip_prefix("Unnameable(")
        .and_then(|r| r.strip_suffix(')'))
        .and_then(|r| url::Url::parse(r).ok())
        .ok_or(Refused::Unseen)?;
    if url.scheme() != "https" {
        return Ok(None);
    }
    let host = url.host_str().ok_or(Refused::Unseen)?;
    let port = url.port_or_known_default().ok_or(Refused::Unseen)?;
    Ok(Some((
        host.trim_matches(['[', ']']).to_ascii_lowercase(),
        port,
    )))
}

impl<S, R> Service<R> for ObserveService<S>
where
    S: Service<R, Error = BoxError> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
    R: std::fmt::Debug + Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let target = https_target(&format!("{req:?}"));
        let layer = self.layer.clone();
        // (The service that was polled ready is the one that is called.)
        let spare = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, spare);
        Box::pin(async move {
            let (conn, seen) = whinchat_tls::observed(inner.call(req)).await;
            let conn = conn?;
            // (Not https, because the policy allowed it: nothing to read.)
            if let Some(key) = target? {
                layer.connected(key, seen)?;
            }
            if layer.handshake_only {
                return Err(Refused::HandshakeOnly.into());
            }
            Ok(conn)
        })
    }
}

impl ObserveLayer {
    /// Notes the handshake `seen` of a connection to `key` and refuses it when
    /// the policy needs a post-quantum key exchange it did not get.
    fn connected(&self, key: (String, u16), seen: Option<Handshake>) -> Result<(), Refused> {
        let mut st = lock(&self.state);
        let required = st.policy.require_quantum_safe;
        match seen {
            Some(hs) => {
                let pq = hs.post_quantum();
                st.handshake = Some((key, hs));
                if required && !pq {
                    return Err(Refused::NotQuantumSafe);
                }
            }
            None if required => return Err(Refused::Unseen),
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_read_from_the_printed_request() {
        let t = |s: &str| https_target(s);
        assert_eq!(
            t("Unnameable(https://Cloud.Example.invalid:8443/)"),
            Ok(Some(("cloud.example.invalid".into(), 8443)))
        );
        assert_eq!(
            t("Unnameable(https://[::1]/)"),
            Ok(Some(("::1".into(), 443)))
        );
        assert_eq!(t("Unnameable(http://cloud.example.invalid/)"), Ok(None));
        // What cannot be read is not vouched for.
        assert_eq!(t("something else"), Err(Refused::Unseen));
        assert_eq!(t("Unnameable(nothing)"), Err(Refused::Unseen));
    }
}
