//! Backend-independent protocol layer.
//!
//! A service backend implements [`Backend`]; the interface only ever talks
//! to this trait and never to a concrete service.

pub mod backend;
pub mod error;
pub mod event;
pub mod i18n;
pub mod model;
pub mod privacy;
pub mod security;

pub use backend::{Backend, BackendFactory, BoxFuture, BoxStream, option};
pub use error::{Error, ErrorKind, Result};
pub use event::{ConnectionState, Event};
pub use model::{
    Account, AccountId, AccountKind, Capabilities, Conversation, ConversationId, ConversationKind,
    Message, MessageId, Presence, Sender, SignInMethod, SignInPrompt,
};
pub use privacy::{DataCategory, DataFlow, DataSheet, PrivacySettings, TrafficRecord};
pub use security::{
    EndToEndInfo, ProtectionLevel, SecurityInfo, SecurityPolicy, TransportInfo, Verification,
};

#[cfg(test)]
mod wire_tests {
    use super::*;

    /// A backend can later run as its own process behind IPC: every type that
    /// crosses the `Backend` trait must survive a serialisation round trip.
    fn round_trip<T>(v: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let text = serde_json::to_string(v).expect("serialises");
        let back: T = serde_json::from_str(&text).expect("deserialises");
        assert_eq!(&back, v, "{text}");
    }

    #[test]
    fn all_types_of_the_trait_round_trip() {
        let acc = AccountId("a".into());
        let conv = ConversationId("c".into());
        round_trip(&Account {
            id: acc.clone(),
            display_name: "n".into(),
            kind: AccountKind::Work,
            active: true,
        });
        round_trip(&Conversation {
            id: conv.clone(),
            title: "t".into(),
            kind: ConversationKind::Channel,
            last_activity_ms: Some(1),
            preview: None,
            muted: false,
            unread: 3,
        });
        let msg = Message {
            id: MessageId("m".into()),
            conversation: conv.clone(),
            sender: Sender {
                id: Some(acc),
                name: "s".into(),
            },
            text: "x".into(),
            sent_at_ms: None,
            attachments: vec!["f".into()],
            from_me: false,
        };
        round_trip(&msg);
        round_trip(&SignInPrompt {
            id: 1,
            method: SignInMethod::Browser,
            url: "u".into(),
            user_code: None,
            expires_in_secs: Some(5),
            needs_response: true,
        });
        round_trip(&Capabilities::default());
        round_trip(&Presence::DoNotDisturb);
        round_trip(&SecurityPolicy::default());
        round_trip(&PrivacySettings::default());
        round_trip(&SecurityInfo {
            transport: TransportInfo {
                secure: true,
                tls_version: Some("TLS 1.3".into()),
                key_exchange: Some("X25519MLKEM768".into()),
                post_quantum: true,
                host: "h".into(),
            },
            end_to_end: EndToEndInfo {
                enabled: false,
                method: None,
                post_quantum: false,
                verification: Verification::NotApplicable,
            },
        });
        round_trip(&DataSheet {
            backend: "b".into(),
            flows: vec![DataFlow {
                feature: "messages".into(),
                hosts: vec!["h".into()],
                categories: vec![DataCategory::Messages],
                third_party: false,
                optional: false,
            }],
        });
        let record = TrafficRecord {
            time_ms: 1,
            host: "h".into(),
            feature: "f".into(),
            category: DataCategory::Metadata,
            bytes_out: 1,
            bytes_in: 2,
        };
        round_trip(&record);
        round_trip(&Error::new(ErrorKind::InsecureConnection, "refused"));
        for e in [
            Event::Connection(ConnectionState::Reconnecting),
            Event::Message(msg),
            Event::Presence {
                account: AccountId("a".into()),
                presence: Presence::Away,
            },
            Event::Unread {
                conversation: conv.clone(),
                count: 2,
            },
            Event::Typing {
                conversation: conv,
                sender: Sender {
                    id: None,
                    name: "s".into(),
                },
                active: true,
            },
            Event::Traffic(record),
        ] {
            round_trip(&e);
        }
    }
}
