//! What a backend reports about the protection of its connections.
//!
//! An interface shows only what was actually negotiated: a backend fills
//! these records from the live connection (TLS session, end-to-end state),
//! never from configuration.

/// How well a conversation is protected, from weakest to strongest.
#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub enum ProtectionLevel {
    /// No transport encryption.
    Unprotected,
    /// Encrypted in transit; the provider can read the messages.
    Encrypted,
    /// Only the participants can read the messages.
    EndToEnd,
    /// End-to-end encrypted, and both the end-to-end method and the
    /// transport use post-quantum cryptography.
    QuantumSafe,
}

/// The transport of the weakest connection that carries a conversation's
/// messages (sending or receiving).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TransportInfo {
    /// The connection is TLS-protected and its certificate was verified.
    pub secure: bool,
    /// For example `TLS 1.3`; `None` when not secure.
    pub tls_version: Option<String>,
    /// The key exchange group that was negotiated, for example
    /// `X25519MLKEM768`; `None` when unknown or not secure.
    pub key_exchange: Option<String>,
    /// The negotiated key exchange is a post-quantum hybrid.
    pub post_quantum: bool,
    /// The host this describes.
    pub host: String,
}

/// Whether the other side's keys were checked by the person.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verification {
    /// There is no end-to-end encryption to verify.
    NotApplicable,
    Unverified,
    Verified,
    /// Some of the other side's keys are verified, some are not (a group
    /// conversation, or a person with several devices).
    Partial,
}

/// End-to-end encryption of a conversation.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EndToEndInfo {
    pub enabled: bool,
    /// The method, for example `Olm` or `MLS`; `None` when not enabled.
    pub method: Option<String>,
    /// The method uses post-quantum cryptography.
    pub post_quantum: bool,
    pub verification: Verification,
}

/// The protection of one account's connection, or of one conversation.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SecurityInfo {
    pub transport: TransportInfo,
    pub end_to_end: EndToEndInfo,
}

impl SecurityInfo {
    /// The level that follows from what was negotiated.
    #[must_use]
    pub fn level(&self) -> ProtectionLevel {
        let (t, e) = (&self.transport, &self.end_to_end);
        if !t.secure {
            ProtectionLevel::Unprotected
        } else if !e.enabled {
            ProtectionLevel::Encrypted
        } else if e.post_quantum && t.post_quantum {
            ProtectionLevel::QuantumSafe
        } else {
            ProtectionLevel::EndToEnd
        }
    }
}

/// The rules the person set for the connections of one account. A backend
/// enforces them when it connects: a connection that breaks them is refused
/// with [`crate::ErrorKind::InsecureConnection`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecurityPolicy {
    /// Connections without TLS are allowed (off by default).
    pub allow_unprotected: bool,
    /// Only connections whose key exchange is post-quantum are allowed.
    pub require_quantum_safe: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::fn_params_excessive_bools)] // four flags of a test table
    fn info(secure: bool, t_pq: bool, e2e: bool, e_pq: bool) -> SecurityInfo {
        SecurityInfo {
            transport: TransportInfo {
                secure,
                tls_version: secure.then(|| "TLS 1.3".into()),
                key_exchange: None,
                post_quantum: t_pq,
                host: "example.invalid".into(),
            },
            end_to_end: EndToEndInfo {
                enabled: e2e,
                method: e2e.then(|| "Test".into()),
                post_quantum: e_pq,
                verification: Verification::NotApplicable,
            },
        }
    }

    #[test]
    fn the_level_follows_what_was_negotiated() {
        use ProtectionLevel::*;
        assert_eq!(info(false, false, false, false).level(), Unprotected);
        // End-to-end claims on an unprotected transport do not count.
        assert_eq!(info(false, false, true, true).level(), Unprotected);
        assert_eq!(info(true, true, false, false).level(), Encrypted);
        assert_eq!(info(true, false, true, true).level(), EndToEnd);
        assert_eq!(info(true, true, true, false).level(), EndToEnd);
        assert_eq!(info(true, true, true, true).level(), QuantumSafe);
        assert!(Unprotected < Encrypted && EndToEnd < QuantumSafe);
    }
}
