//! Backend-independent protocol layer.
//!
//! A service backend implements [`Backend`]; the interface only ever talks
//! to this trait and never to a concrete service.

pub mod attachment;
pub mod backend;
pub mod calendar;
pub mod calls;
pub mod content;
#[cfg(feature = "contract")]
pub mod contract;
pub mod error;
pub mod event;
pub mod filename;
pub mod i18n;
pub mod keybackup;
#[cfg(unix)]
pub mod layout;
pub mod model;
pub mod paging;
pub mod paths;
pub mod privacy;
pub mod richtext;
pub mod secrets;
pub mod security;
pub mod spaces;
pub mod transfer;
pub mod verification;

pub use attachment::{
    Attachment, AttachmentChunk, AttachmentKind, AttachmentSource, AttachmentUpload, CHUNK_BYTES,
    MAX_ATTACHMENT_BYTES, MAX_INLINE_BYTES, MAX_WAVEFORM_VALUES, VoiceMeta,
};
pub use backend::{Backend, BackendFactory, BoxFuture, BoxStream, option};
pub use calendar::{BusyStatus, Calendar, CalendarEvent, CalendarEventId, CalendarId, TimeRange};
pub use calls::{
    Block, CallDirection, CallError, CallEvent, CallId, CallInfo, CallInput, CallKind, CallNotice,
    CallPeer, CallSecurity, CallSignal, CallState, EndReason, IceServer, InvalidTransition,
    NoticeKind, RemoteEvent,
};
pub use error::{Error, ErrorKind, Result};
pub use event::{ConnectionState, Event};
pub use filename::{MAX_FILENAME_BYTES, sanitize_filename};
pub use keybackup::{KeyBackupState, RecoveryKey};
pub use model::{
    Account, AccountId, AccountKind, AttachmentId, Capabilities, Conversation, ConversationId,
    ConversationKind, MAX_POLL_OPTIONS, Member, Mention, Message, MessageId, MuteSetting, NewPoll,
    OutgoingMessage, Person, Poll, PollOption, Presence, Reaction, ReactionAction, ReplyRef,
    RichText, Sender, SignInMethod, SignInOutcome, SignInPrompt,
};
pub use paging::{ConversationPage, MAX_PAGE, PageSnapshot, page_of, search_titles};
pub use privacy::{DataCategory, DataFlow, DataSheet, PrivacySettings, TrafficRecord};
pub use security::{
    EndToEndInfo, ProtectionLevel, SecurityInfo, SecurityPolicy, TransportInfo, Verification,
};
pub use spaces::{IdentityProvider, Space, SpaceChildKind, SpaceRoom, SsoOptions};
pub use transfer::{DownloadGuard, Expect};
pub use verification::{VerificationEmoji, VerificationId, VerificationInfo, VerificationState};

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
            attachment_info: vec![Attachment {
                id: AttachmentId("att".into()),
                name: "f".into(),
                mime: "image/png".into(),
                size: Some(12),
                kind: AttachmentKind::Image,
                thumbnail_available: true,
            }],
            reactions: vec![Reaction {
                emoji: "+1".into(),
                count: 2,
                mine: true,
            }],
            edited: true,
            deleted: false,
            reply_to: Some(ReplyRef {
                id: MessageId("q".into()),
                sender_name: Some("s".into()),
                preview: None,
            }),
            mentions: vec![Mention {
                start: 0,
                len: 2,
                account_or_user_id: AccountId("a".into()),
            }],
            mentions_me: false,
            thread_root: None,
            poll: None,
            failed: false,
        };
        round_trip(&msg);
        round_trip(&SignInPrompt {
            id: 1,
            method: SignInMethod::Browser,
            url: "u".into(),
            user_code: None,
            expires_in_secs: Some(5),
            needs_response: true,
            hint: String::new(),
        });
        round_trip(&Capabilities::default());
        round_trip(&Capabilities {
            password_sign_in: true,
            device_verification: true,
            ..Capabilities::default()
        });
        round_trip(&Capabilities {
            call_audio: true,
            call_video: true,
            call_security: CallSecurity::TransportOnly,
            ..Capabilities::default()
        });
        let call = CallId("call".into());
        round_trip(&CallInfo {
            id: call.clone(),
            conversation: conv.clone(),
            direction: CallDirection::Incoming,
            kind: CallKind::Video,
            peer: "p".into(),
            group: false,
            security: CallSecurity::None,
        });
        for state in [
            CallState::Ringing,
            CallState::Ended(EndReason::Failed(CallError::Ice)),
        ] {
            round_trip(&state);
        }
        round_trip(&IceServer {
            urls: vec!["stun:s.example.invalid:3478".into()],
            username: None,
            credential: Some("c".into()),
        });
        for event in [
            CallEvent::Remote {
                call: call.clone(),
                event: RemoteEvent::Busy,
            },
            CallEvent::Signal {
                call: call.clone(),
                peer: "s1".into(),
                signal: CallSignal::Candidate("candidate:1 1 udp 1 192.0.2.1 9 typ host".into()),
            },
            CallEvent::PeerJoined {
                call,
                peer: CallPeer {
                    id: "s1".into(),
                    name: "n".into(),
                },
            },
            CallEvent::Notice(CallNotice {
                conversation: ConversationId("c".into()),
                kind: CallKind::Video,
                peer: "n".into(),
                what: NoticeKind::Missed,
            }),
        ] {
            round_trip(&Event::Call(event));
        }
        round_trip(&Verification::Partial);
        round_trip(&Member {
            person: Person {
                id: AccountId("@a:x.invalid".into()),
                display_name: "A".into(),
                detail: None,
            },
            verification: Verification::Verified,
        });
        round_trip(&KeyBackupState::Incomplete);
        round_trip(&Space {
            id: conv.clone(),
            name: "S".into(),
            parents: vec![ConversationId("p".into())],
            children: vec![ConversationId("r".into())],
            invited: true,
        });
        round_trip(&SpaceRoom {
            id: conv.clone(),
            name: "R".into(),
            topic: Some("t".into()),
            kind: SpaceChildKind::Space,
            joined_members: 3,
            joined: false,
            suggested: true,
            via: vec!["example.invalid".into()],
        });
        round_trip(&SsoOptions {
            password: true,
            sso: true,
            providers: vec![IdentityProvider {
                id: "oidc-demo".into(),
                name: "Demo".into(),
            }],
        });
        round_trip(&RecoveryKey::new("k".into()));
        round_trip(&Capabilities {
            calendar_read: true,
            max_attachment_bytes: MAX_ATTACHMENT_BYTES,
            ..Capabilities::default()
        });
        for source in [
            AttachmentSource::Path("staging/f.bin".into()),
            AttachmentSource::Inline(vec![0, 1, 255]),
        ] {
            round_trip(&AttachmentUpload {
                voice: None,
                name: "f.bin".into(),
                mime: "application/octet-stream".into(),
                size: 3,
                bytes_source: source,
            });
        }
        round_trip(&AttachmentChunk {
            offset: 65536,
            data: vec![1, 2, 3],
        });
        round_trip(&OutgoingMessage {
            text: "hi @a".into(),
            reply_to: Some(MessageId("q".into())),
            mentions: vec![Mention {
                start: 3,
                len: 2,
                account_or_user_id: AccountId("a".into()),
            }],
            format: Some(richtext::Document::parse(
                "**hi** {color:red}@a{/color}\n- x",
                &[],
                false,
            )),
        });
        round_trip(&Message {
            mentions_me: true,
            thread_root: Some(MessageId("root".into())),
            poll: Some(Poll {
                question: "q".into(),
                options: vec![PollOption {
                    id: "1".into(),
                    text: "a".into(),
                    votes: 2,
                    mine: true,
                }],
                multiple: true,
                closed: false,
            }),
            failed: true,
            ..Message::default()
        });
        round_trip(&Person {
            id: AccountId("a".into()),
            display_name: "Demo".into(),
            detail: None,
        });
        for a in [ReactionAction::Add, ReactionAction::Remove] {
            round_trip(&a);
        }
        for m in [
            MuteSetting::Off,
            MuteSetting::Until(1),
            MuteSetting::Forever,
        ] {
            round_trip(&m);
        }
        let event = CalendarEvent {
            id: CalendarEventId("e".into()),
            calendar_id: CalendarId("cal".into()),
            title: None,
            start_ms: 1,
            end_ms: 2,
            all_day: false,
            busy_status: BusyStatus::OutOfOffice,
            organizer: Some("o".into()),
            location: None,
            online_meeting_url: Some("https://meet.example.invalid/x".into()),
            etag: Some("v1".into()),
            origin_marker: Some("sync:1".into()),
            recurring: true,
        };
        round_trip(&event);
        round_trip(&Calendar {
            id: CalendarId("cal".into()),
            name: "n".into(),
            writable: true,
            primary: true,
        });
        round_trip(&TimeRange {
            start_ms: 1,
            end_ms: 2,
        });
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
            Event::Message(msg.clone()),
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
            Event::MessageEdited(msg.clone()),
            Event::MessageDeleted {
                conversation: ConversationId("c".into()),
                message: MessageId("m".into()),
            },
            Event::ReactionsChanged {
                conversation: ConversationId("c".into()),
                message: MessageId("m".into()),
                reactions: msg.reactions.clone(),
            },
            Event::Verification(VerificationInfo {
                id: VerificationId("v".into()),
                with: AccountId("a".into()),
                state: VerificationState::EmojisReady(vec![VerificationEmoji {
                    symbol: "x".into(),
                    description: "Dog".into(),
                }]),
            }),
            Event::Verification(VerificationInfo {
                id: VerificationId("v".into()),
                with: AccountId("a".into()),
                state: VerificationState::Cancelled {
                    reason: "no".into(),
                },
            }),
            Event::CalendarChanged { calendar: None },
            Event::CalendarChanged {
                calendar: Some(CalendarId("cal".into())),
            },
        ] {
            round_trip(&e);
        }
    }

    /// Data from before the contract grew (no new fields) still reads.
    #[test]
    fn old_wire_data_still_reads() {
        let old = r#"{"id":"m","conversation":"c","sender":{"id":null,"name":"s"},"text":"x","sent_at_ms":null,"attachments":[],"from_me":false}"#;
        let m: Message = serde_json::from_str(old).expect("old message reads");
        assert!(m.reactions.is_empty() && !m.edited && !m.deleted && m.reply_to.is_none());
        let caps: Capabilities = serde_json::from_str(r#"{"calendar":true}"#).unwrap();
        assert!(caps.calendar && !caps.calendar_read && caps.max_attachment_bytes == 0);
    }

    #[test]
    fn new_capability_flags_default_to_false() {
        let c = Capabilities::default();
        assert!(
            !(c.replies
                || c.mentions
                || c.people_search
                || c.edit_messages
                || c.delete_messages
                || c.calendar_read
                || c.calendar_write
                || c.calendar
                || c.reactions
                || c.attachments
                || c.password_sign_in
                || c.device_verification
                || c.key_backup
                || c.call_audio
                || c.call_video
                || c.call_screen_share
                || c.call_group
                || c.call_reoffer)
                && c.max_attachment_bytes == 0
                && c.call_security == CallSecurity::None
        );
    }
}
