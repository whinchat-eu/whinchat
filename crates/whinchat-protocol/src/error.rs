//! Errors every backend reports in the same shape.

use std::fmt;

/// What went wrong, in terms an interface can act on.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// No account is signed in; the interface should offer to sign in.
    NotSignedIn,
    /// The sign-in ran out and could not be renewed; sign in again.
    SessionExpired,
    /// The user turned the sign-in down on the service's page.
    SignInDeclined,
    /// The sign-in code ran out before it was used.
    SignInExpired,
    /// The organisation or the service does not allow this sign-in.
    SignInBlocked,
    /// The service could not be reached or the connection broke.
    Network,
    /// The service is limiting requests; try again later.
    RateLimited,
    /// The conversation or message does not exist (any more).
    NotFound,
    /// The account may not do this.
    PermissionDenied,
    /// The request itself was wrong, for example an empty message.
    InvalidInput,
    /// The account's security policy refuses this connection (no TLS, or
    /// not post-quantum while that is required).
    InsecureConnection,
    /// The thing changed since the caller last saw it (a stale `etag`);
    /// fetch it again.
    Conflict,
    /// This backend does not offer the operation.
    Unsupported,
    /// Anything else the service reported.
    Service,
}

/// An error from a backend. The message is meant for people and never holds
/// credentials or tokens.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
}

/// Result of every backend operation.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// A new error. `message` must not contain credentials.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// What went wrong.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The text for people.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether trying the same request again later may work.
    pub fn is_retryable(&self) -> bool {
        matches!(self.kind, ErrorKind::Network | ErrorKind::RateLimited)
    }

    /// Whether the interface should send the user to sign in.
    pub fn needs_sign_in(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::NotSignedIn | ErrorKind::SessionExpired
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_tell_what_to_do() {
        let net = Error::new(ErrorKind::Network, "no route");
        assert!(net.is_retryable() && !net.needs_sign_in());
        let gone = Error::new(ErrorKind::SessionExpired, "expired");
        assert!(gone.needs_sign_in() && !gone.is_retryable());
        assert_eq!(net.to_string(), "no route");
        assert_eq!(net.kind(), ErrorKind::Network);
    }
}
