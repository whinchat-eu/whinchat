//! The wire format: every variant round-trips, and no input breaks a decoder.

use std::collections::{BTreeMap, BTreeSet};

use whinchat_ipc::wire::{
    CHUNK_ITEMS, Data, Frame, Hello, MAX_FRAME_BYTES, Redacted, Request, Response, WIRE_VERSION,
    Welcome, WireError, WireEvent, decode_frame, decode_message, encode_frame,
};
use whinchat_protocol::richtext::Document;
use whinchat_protocol::*;

fn acc() -> AccountId {
    AccountId("a@example.invalid".into())
}
fn conv() -> ConversationId {
    ConversationId("c1".into())
}
fn msg_id() -> MessageId {
    MessageId("m1".into())
}
fn att() -> AttachmentId {
    AttachmentId("f1".into())
}
fn account() -> Account {
    Account {
        id: acc(),
        display_name: "Demo".into(),
        kind: AccountKind::Work,
        active: true,
    }
}
fn prompt() -> SignInPrompt {
    SignInPrompt {
        id: 3,
        method: SignInMethod::Browser,
        url: "https://login.example.invalid/".into(),
        user_code: Some("X".into()),
        expires_in_secs: Some(60),
        needs_response: true,
        hint: String::new(),
    }
}
fn message() -> Message {
    Message {
        id: msg_id(),
        conversation: conv(),
        text: "hello".into(),
        reply_to: Some(ReplyRef {
            id: MessageId("q".into()),
            sender_name: None,
            preview: Some("p".into()),
        }),
        reactions: vec![Reaction {
            emoji: "x".into(),
            count: 2,
            mine: true,
        }],
        mentions: vec![Mention {
            start: 1,
            len: 2,
            account_or_user_id: acc(),
        }],
        mentions_me: true,
        thread_root: Some(MessageId("root".into())),
        poll: Some(Poll {
            question: "q".into(),
            options: vec![PollOption {
                id: "1".into(),
                text: "a".into(),
                votes: 1,
                mine: false,
            }],
            multiple: false,
            closed: false,
        }),
        attachment_info: vec![Attachment {
            id: att(),
            name: "n".into(),
            mime: "text/plain".into(),
            size: Some(5),
            kind: AttachmentKind::Document,
            thumbnail_available: true,
        }],
        failed: true,
        ..Message::default()
    }
}
fn conversation() -> Conversation {
    Conversation {
        id: conv(),
        title: "t".into(),
        kind: ConversationKind::Direct,
        last_activity_ms: Some(1),
        preview: None,
        muted: true,
        unread: 2,
    }
}
fn cal_event() -> CalendarEvent {
    CalendarEvent {
        id: CalendarEventId("e".into()),
        title: Some("t".into()),
        busy_status: BusyStatus::Busy,
        etag: Some("1".into()),
        ..CalendarEvent::default()
    }
}
fn security() -> SecurityInfo {
    SecurityInfo {
        transport: TransportInfo {
            secure: true,
            tls_version: Some("1.3".into()),
            key_exchange: None,
            post_quantum: false,
            host: "h.example.invalid".into(),
        },
        end_to_end: EndToEndInfo {
            enabled: false,
            method: None,
            post_quantum: false,
            verification: Verification::Unverified,
        },
    }
}
fn upload() -> AttachmentUpload {
    AttachmentUpload {
        voice: None,
        name: "f".into(),
        mime: String::new(),
        size: 3,
        bytes_source: AttachmentSource::Inline(vec![1, 2, 3]),
    }
}
/// A recording: the same file with the length and waveform of a voice message.
fn voice_upload() -> AttachmentUpload {
    AttachmentUpload {
        voice: Some(whinchat_protocol::VoiceMeta {
            duration_ms: 4200,
            waveform: vec![0, 10, 255],
        }),
        name: "voice-message.ogg".into(),
        mime: "audio/ogg".into(),
        size: 3,
        bytes_source: AttachmentSource::Inline(vec![1, 2, 3]),
    }
}
fn sheet() -> DataSheet {
    DataSheet {
        backend: "b".into(),
        flows: vec![DataFlow {
            feature: "messages".into(),
            hosts: vec!["h.example.invalid".into()],
            categories: vec![DataCategory::Messages],
            third_party: false,
            optional: false,
        }],
    }
}
fn error() -> Error {
    Error::new(ErrorKind::Conflict, "stale")
}

fn requests() -> Vec<Request> {
    let (a, c, m) = (acc(), conv(), msg_id());
    vec![
        Request::Id,
        Request::Capabilities,
        Request::DataSheet,
        Request::Accounts,
        Request::BeginSignIn {
            method: SignInMethod::DeviceCode,
            kind: AccountKind::Personal,
        },
        Request::CompleteSignIn {
            prompt: prompt(),
            response: Some("r".into()),
        },
        Request::SignInWithPassword {
            user: "@demo:example.invalid".into(),
            password: Redacted("demo-password".into()),
            kind: AccountKind::Personal,
        },
        Request::ContinueSignIn {
            prompt: prompt(),
            input: whinchat_ipc::wire::Redacted("secret".into()),
        },
        Request::SignOut { account: a.clone() },
        Request::Conversations {
            account: a.clone(),
            limit: 50,
        },
        Request::Messages {
            account: a.clone(),
            conversation: c.clone(),
            limit: 20,
        },
        Request::SendMessage {
            account: a.clone(),
            conversation: c.clone(),
            text: "t".into(),
        },
        Request::MarkRead {
            account: a.clone(),
            conversation: c.clone(),
        },
        Request::Presence { account: a.clone() },
        Request::SetPresence {
            account: a.clone(),
            presence: Some(Presence::Away),
        },
        Request::Events { account: a.clone() },
        Request::Security {
            account: a.clone(),
            conversation: Some(c.clone()),
        },
        Request::SetPrivacy {
            account: a.clone(),
            settings: PrivacySettings::default(),
        },
        Request::SetSecurityPolicy {
            account: a.clone(),
            policy: SecurityPolicy {
                allow_unprotected: false,
                require_quantum_safe: true,
            },
        },
        Request::SendAttachment {
            account: a.clone(),
            conversation: c.clone(),
            upload: upload(),
        },
        Request::SendAttachment {
            account: a.clone(),
            conversation: c.clone(),
            upload: voice_upload(),
        },
        Request::FetchAttachment {
            account: a.clone(),
            conversation: c.clone(),
            attachment: att(),
            max_bytes: 9,
        },
        Request::FetchThumbnail {
            account: a.clone(),
            conversation: c.clone(),
            attachment: att(),
            max_bytes: 9,
        },
        Request::SendMessageWith {
            account: a.clone(),
            conversation: c.clone(),
            message: OutgoingMessage {
                text: "t".into(),
                reply_to: Some(m.clone()),
                mentions: Vec::new(),
                format: Some(Document::parse(
                    "**b** [l](https://example.invalid/)",
                    &[],
                    false,
                )),
            },
        },
        Request::EditMessageWith {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
            edit: OutgoingMessage {
                text: "e".into(),
                format: Some(Document::parse("# e", &[], false)),
                ..OutgoingMessage::default()
            },
        },
        Request::EditMessage {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
            text: "e".into(),
            mentions: vec![Mention::default()],
        },
        Request::DeleteMessage {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
        },
        Request::React {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
            emoji: "+".into(),
            action: ReactionAction::Remove,
        },
        Request::SearchPeople {
            account: a.clone(),
            query: "q".into(),
            limit: 5,
        },
        Request::StartVerification {
            account: a.clone(),
            with: AccountId("@other:example.invalid".into()),
        },
        Request::AcceptVerification {
            account: a.clone(),
            verification: VerificationId("v1".into()),
        },
        Request::VerificationEmojis {
            account: a.clone(),
            verification: VerificationId("v1".into()),
        },
        Request::ConfirmVerification {
            account: a.clone(),
            verification: VerificationId("v1".into()),
            matches: true,
        },
        Request::CancelVerification {
            account: a.clone(),
            verification: VerificationId("v1".into()),
        },
        Request::ListMembers {
            account: a.clone(),
            conversation: ConversationId("c1".into()),
        },
        Request::KeyBackupState { account: a.clone() },
        Request::EnableKeyBackup { account: a.clone() },
        Request::RestoreKeyBackup {
            account: a.clone(),
            recovery_key: RecoveryKey::new("k".into()),
        },
        Request::ListCalendars { account: a.clone() },
        Request::ListEvents {
            account: a.clone(),
            range: TimeRange {
                start_ms: -5,
                end_ms: 5,
            },
        },
        Request::CreateEvent {
            account: a.clone(),
            event: cal_event(),
        },
        Request::UpdateEvent {
            account: a.clone(),
            event: cal_event(),
        },
        Request::DeleteEvent {
            account: a.clone(),
            calendar: CalendarId("k".into()),
            event: CalendarEventId("e".into()),
            etag: None,
        },
        Request::FactoryId,
        Request::FactoryCreate {
            profile: "p".into(),
            options: BTreeMap::from([("server".into(), "s".into())]),
        },
        Request::FactoryRemoveProfile {
            profile: "p".into(),
        },
        Request::FactoryProfiles,
        Request::MarkUnread {
            account: a.clone(),
            conversation: c.clone(),
            unread: true,
        },
        Request::SetMuted {
            account: a.clone(),
            conversation: c.clone(),
            mute: MuteSetting::Until(9),
        },
        Request::SsoOptions,
        Request::BeginSsoSignIn {
            provider: Some("oidc-demo".into()),
            redirect: "http://127.0.0.1:1/x".into(),
        },
        Request::ListSpaces { account: a.clone() },
        Request::SpaceHierarchy {
            account: a.clone(),
            space: ConversationId("!s:example.invalid".into()),
            limit: 50,
        },
        Request::JoinSpaceRoom {
            account: a.clone(),
            room: ConversationId("!r:example.invalid".into()),
            via: vec!["example.invalid".into()],
        },
        Request::PinMessage {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
        },
        Request::UnpinMessage {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
        },
        Request::ListPinned {
            account: a.clone(),
            conversation: c.clone(),
            limit: 50,
        },
        Request::CreatePoll {
            account: a.clone(),
            conversation: c.clone(),
            poll: NewPoll {
                question: "q".into(),
                options: vec!["a".into(), "b".into()],
                multiple: true,
            },
        },
        Request::VotePoll {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
            options: vec!["1".into()],
        },
        Request::ClosePoll {
            account: a.clone(),
            conversation: c.clone(),
            message: m.clone(),
        },
        Request::SendInThread {
            account: a.clone(),
            conversation: c.clone(),
            root: m,
            message: OutgoingMessage {
                text: "t".into(),
                reply_to: None,
                mentions: vec![Mention::default()],
                format: None,
            },
        },
        Request::StartCall {
            account: a.clone(),
            conversation: c,
            kind: CallKind::Video,
        },
        Request::AcceptCall {
            account: a.clone(),
            call: CallId("k".into()),
            kind: CallKind::Audio,
        },
        Request::DeclineCall {
            account: a.clone(),
            call: CallId("k".into()),
        },
        Request::Hangup {
            account: a.clone(),
            call: CallId("k".into()),
        },
        Request::SendCallSignal {
            account: a.clone(),
            call: CallId("k".into()),
            peer: "s1".into(),
            signal: CallSignal::Offer("v=0".into()),
        },
        Request::CallIceServers { account: a.clone() },
        Request::ConversationsPage {
            account: a.clone(),
            cursor: Some("50".into()),
            limit: 50,
        },
        Request::SearchConversations {
            account: a,
            query: "garden".into(),
            limit: 20,
        },
    ]
}

/// Exhaustive on purpose: a new variant does not compile until it is named
/// here, and `EXPECTED_*` then has to grow with `requests()` and friends.
fn request_name(r: &Request) -> &'static str {
    use Request::*;
    match r {
        Id => "Id",
        Capabilities => "Capabilities",
        DataSheet => "DataSheet",
        Accounts => "Accounts",
        BeginSignIn { .. } => "BeginSignIn",
        CompleteSignIn { .. } => "CompleteSignIn",
        SignInWithPassword { .. } => "SignInWithPassword",
        ContinueSignIn { .. } => "ContinueSignIn",
        SignOut { .. } => "SignOut",
        Conversations { .. } => "Conversations",
        Messages { .. } => "Messages",
        SendMessage { .. } => "SendMessage",
        MarkRead { .. } => "MarkRead",
        Presence { .. } => "Presence",
        SetPresence { .. } => "SetPresence",
        Events { .. } => "Events",
        Security { .. } => "Security",
        SetPrivacy { .. } => "SetPrivacy",
        SetSecurityPolicy { .. } => "SetSecurityPolicy",
        SendAttachment { .. } => "SendAttachment",
        FetchAttachment { .. } => "FetchAttachment",
        FetchThumbnail { .. } => "FetchThumbnail",
        SendMessageWith { .. } => "SendMessageWith",
        EditMessage { .. } => "EditMessage",
        EditMessageWith { .. } => "EditMessageWith",
        DeleteMessage { .. } => "DeleteMessage",
        React { .. } => "React",
        SearchPeople { .. } => "SearchPeople",
        StartVerification { .. } => "StartVerification",
        AcceptVerification { .. } => "AcceptVerification",
        VerificationEmojis { .. } => "VerificationEmojis",
        ConfirmVerification { .. } => "ConfirmVerification",
        CancelVerification { .. } => "CancelVerification",
        ListMembers { .. } => "ListMembers",
        KeyBackupState { .. } => "KeyBackupState",
        EnableKeyBackup { .. } => "EnableKeyBackup",
        RestoreKeyBackup { .. } => "RestoreKeyBackup",
        ListCalendars { .. } => "ListCalendars",
        ListEvents { .. } => "ListEvents",
        CreateEvent { .. } => "CreateEvent",
        UpdateEvent { .. } => "UpdateEvent",
        DeleteEvent { .. } => "DeleteEvent",
        FactoryId => "FactoryId",
        FactoryCreate { .. } => "FactoryCreate",
        FactoryRemoveProfile { .. } => "FactoryRemoveProfile",
        FactoryProfiles => "FactoryProfiles",
        MarkUnread { .. } => "MarkUnread",
        SetMuted { .. } => "SetMuted",
        SsoOptions => "SsoOptions",
        BeginSsoSignIn { .. } => "BeginSsoSignIn",
        ListSpaces { .. } => "ListSpaces",
        SpaceHierarchy { .. } => "SpaceHierarchy",
        JoinSpaceRoom { .. } => "JoinSpaceRoom",
        PinMessage { .. } => "PinMessage",
        UnpinMessage { .. } => "UnpinMessage",
        ListPinned { .. } => "ListPinned",
        CreatePoll { .. } => "CreatePoll",
        VotePoll { .. } => "VotePoll",
        ClosePoll { .. } => "ClosePoll",
        SendInThread { .. } => "SendInThread",
        StartCall { .. } => "StartCall",
        AcceptCall { .. } => "AcceptCall",
        DeclineCall { .. } => "DeclineCall",
        Hangup { .. } => "Hangup",
        SendCallSignal { .. } => "SendCallSignal",
        CallIceServers { .. } => "CallIceServers",
        ConversationsPage { .. } => "ConversationsPage",
        SearchConversations { .. } => "SearchConversations",
    }
}

fn responses() -> Vec<Response> {
    vec![
        Response::Err(error()),
        Response::Unit,
        Response::Text("t".into()),
        Response::Strings(vec!["a".into(), "b".into()]),
        Response::Capabilities(Capabilities {
            attachments: true,
            max_attachment_bytes: 7,
            ..Capabilities::default()
        }),
        Response::DataSheet(sheet()),
        Response::Accounts(vec![account()]),
        Response::SignInPrompt(prompt()),
        Response::Account(account()),
        Response::Presence(Presence::DoNotDisturb),
        Response::Security(security()),
        Response::VerificationEmojis(vec![VerificationEmoji {
            symbol: "D".into(),
            description: "Dog".into(),
        }]),
        Response::Members(vec![Member {
            person: Person::default(),
            verification: Verification::Verified,
        }]),
        Response::KeyBackupState(KeyBackupState::Enabled),
        Response::RecoveryKey(RecoveryKey::new("k".into())),
        Response::Calendars(vec![Calendar {
            id: CalendarId("k".into()),
            name: "n".into(),
            writable: true,
            primary: false,
        }]),
        Response::CalendarEvent(cal_event()),
        Response::Done { total: 12 },
        Response::StreamOpen,
        Response::SsoOptions(SsoOptions {
            password: true,
            sso: true,
            providers: vec![IdentityProvider {
                id: "i".into(),
                name: "n".into(),
            }],
        }),
        Response::Spaces(vec![Space {
            id: conv(),
            name: "s".into(),
            parents: vec![],
            children: vec![conv()],
            invited: false,
        }]),
        Response::SpaceRooms(vec![SpaceRoom {
            id: conv(),
            name: "r".into(),
            topic: None,
            kind: SpaceChildKind::Room,
            joined_members: 1,
            joined: true,
            suggested: false,
            via: vec![],
        }]),
        Response::CallInfo(call_info()),
        Response::IceServers(vec![IceServer {
            urls: vec!["turn:t.example.invalid:3478?transport=udp".into()],
            username: Some("u".into()),
            credential: Some("c".into()),
        }]),
        Response::ConversationPage(ConversationPage {
            conversations: vec![],
            next: Some("50".into()),
        }),
        Response::MembersCut(vec![Member {
            person: Person::default(),
            verification: Verification::Unverified,
        }]),
    ]
}

fn call_info() -> CallInfo {
    CallInfo {
        id: CallId("k".into()),
        conversation: conv(),
        direction: CallDirection::Incoming,
        kind: CallKind::Audio,
        peer: "Demo".into(),
        group: false,
        security: CallSecurity::TransportOnly,
    }
}

fn response_name(r: &Response) -> &'static str {
    use Response::*;
    match r {
        Err(_) => "Err",
        Unit => "Unit",
        Text(_) => "Text",
        Strings(_) => "Strings",
        Capabilities(_) => "Capabilities",
        DataSheet(_) => "DataSheet",
        Accounts(_) => "Accounts",
        SignInPrompt(_) => "SignInPrompt",
        Account(_) => "Account",
        Presence(_) => "Presence",
        Security(_) => "Security",
        VerificationEmojis(_) => "VerificationEmojis",
        Members(_) => "Members",
        KeyBackupState(_) => "KeyBackupState",
        RecoveryKey(_) => "RecoveryKey",
        Calendars(_) => "Calendars",
        CalendarEvent(_) => "CalendarEvent",
        Done { .. } => "Done",
        StreamOpen => "StreamOpen",
        SsoOptions(_) => "SsoOptions",
        Spaces(_) => "Spaces",
        SpaceRooms(_) => "SpaceRooms",
        CallInfo(_) => "CallInfo",
        IceServers(_) => "IceServers",
        ConversationPage(_) => "ConversationPage",
        MembersCut(_) => "MembersCut",
    }
}

fn events() -> Vec<Event> {
    let (c, m) = (conv(), msg_id());
    vec![
        Event::Connection(ConnectionState::Reconnecting),
        Event::Message(message()),
        Event::MessageEdited(message()),
        Event::MessageDeleted {
            conversation: c.clone(),
            message: m.clone(),
        },
        Event::ReactionsChanged {
            conversation: c.clone(),
            message: m,
            reactions: vec![Reaction::default()],
        },
        Event::CalendarChanged {
            calendar: Some(CalendarId("k".into())),
        },
        Event::Presence {
            account: acc(),
            presence: Presence::Busy,
        },
        Event::Unread {
            conversation: c.clone(),
            count: 4,
        },
        Event::Typing {
            conversation: c,
            sender: Sender {
                id: None,
                name: "n".into(),
            },
            active: true,
        },
        Event::Verification(VerificationInfo {
            id: VerificationId("v1".into()),
            with: acc(),
            state: VerificationState::EmojisReady(vec![VerificationEmoji {
                symbol: "D".into(),
                description: "Dog".into(),
            }]),
        }),
        Event::Verification(VerificationInfo {
            id: VerificationId("v2".into()),
            with: acc(),
            state: VerificationState::Cancelled {
                reason: "no".into(),
            },
        }),
        Event::Traffic(TrafficRecord {
            time_ms: 1,
            host: "h".into(),
            feature: "f".into(),
            category: DataCategory::Metadata,
            bytes_out: 2,
            bytes_in: 3,
        }),
        Event::PinsChanged {
            conversation: conv(),
            pinned: vec![msg_id()],
        },
        Event::PollChanged {
            conversation: conv(),
            message: msg_id(),
            poll: Poll {
                question: "q".into(),
                options: vec![PollOption {
                    id: "1".into(),
                    text: "a".into(),
                    votes: 3,
                    mine: true,
                }],
                multiple: false,
                closed: true,
            },
        },
        Event::Call(CallEvent::Incoming(call_info())),
        Event::Call(CallEvent::Signal {
            call: CallId("k".into()),
            peer: "s1".into(),
            signal: CallSignal::Candidate("candidate:1 1 udp 1 192.0.2.1 9 typ host".into()),
        }),
        Event::Call(CallEvent::Remote {
            call: CallId("k".into()),
            event: RemoteEvent::Busy,
        }),
    ]
}

fn datas() -> Vec<Data> {
    vec![
        Data::Conversations(vec![conversation()]),
        Data::Messages(vec![message()]),
        Data::CalendarEvents(vec![cal_event()]),
        Data::People(vec![Person {
            id: acc(),
            display_name: "p".into(),
            detail: Some("d".into()),
        }]),
        Data::Attachment(AttachmentChunk {
            offset: 64,
            data: vec![9; 10],
        }),
        Data::Event(WireEvent::Event(Event::Unread {
            conversation: conv(),
            count: 1,
        })),
        Data::Event(WireEvent::Resync { dropped: 5 }),
    ]
}

fn data_name(d: &Data) -> &'static str {
    match d {
        Data::Conversations(_) => "Conversations",
        Data::Messages(_) => "Messages",
        Data::CalendarEvents(_) => "CalendarEvents",
        Data::People(_) => "People",
        Data::Attachment(_) => "Attachment",
        Data::Event(_) => "Event",
    }
}

fn frames() -> Vec<Frame> {
    let mut v = vec![
        Frame::Hello(Hello {
            wire_version: WIRE_VERSION,
            backend: "b".into(),
            profile: "p".into(),
            account: Some(acc()),
        }),
        Frame::Welcome(Welcome::Accepted {
            wire_version: WIRE_VERSION,
            backend: "b".into(),
            profile: "p".into(),
            capabilities: Capabilities::default(),
            data_sheet: sheet(),
            sandbox: whinchat_sandbox::SandboxReport {
                profile: "b".into(),
                landlock_abi: 9,
                net_ports: vec![443, 8443],
                ..Default::default()
            },
        }),
        Frame::Welcome(Welcome::Rejected {
            wire_version: 9,
            reason: "no".into(),
        }),
        Frame::StreamEnd {
            id: 3,
            error: Some(error()),
        },
        Frame::StreamEnd { id: 3, error: None },
        Frame::Cancel { id: u64::MAX },
        Frame::Credit { id: 1, items: 8 },
        Frame::Ping { nonce: 1 },
        Frame::Pong { nonce: 2 },
        Frame::Shutdown,
    ];
    v.extend(
        requests()
            .into_iter()
            .enumerate()
            .map(|(i, request)| Frame::Request {
                id: i as u64,
                request,
            }),
    );
    v.extend(
        responses()
            .into_iter()
            .enumerate()
            .map(|(i, response)| Frame::Response {
                id: i as u64,
                response,
            }),
    );
    v.extend(
        datas()
            .into_iter()
            .enumerate()
            .map(|(i, data)| Frame::Data { id: i as u64, data }),
    );
    v.extend(events().into_iter().map(|e| Frame::Data {
        id: 1,
        data: Data::Event(WireEvent::Event(e)),
    }));
    v
}

fn frame_name(f: &Frame) -> &'static str {
    match f {
        Frame::Hello(_) => "Hello",
        Frame::Welcome(_) => "Welcome",
        Frame::Request { .. } => "Request",
        Frame::Response { .. } => "Response",
        Frame::Data { .. } => "Data",
        Frame::StreamEnd { .. } => "StreamEnd",
        Frame::Cancel { .. } => "Cancel",
        Frame::Credit { .. } => "Credit",
        Frame::Ping { .. } => "Ping",
        Frame::Pong { .. } => "Pong",
        Frame::Shutdown => "Shutdown",
    }
}

fn distinct<T>(items: &[T], name: impl Fn(&T) -> &'static str) -> usize {
    items.iter().map(name).collect::<BTreeSet<_>>().len()
}

#[test]
fn every_variant_is_in_the_lists() {
    assert_eq!(
        distinct(&requests(), request_name),
        68,
        "one Request per Backend and BackendFactory method"
    );
    assert_eq!(distinct(&responses(), response_name), 26);
    assert_eq!(distinct(&datas(), data_name), 6);
    assert_eq!(distinct(&frames(), frame_name), 11);
    // Event is `non_exhaustive`: ten variants today (the verification one twice,
    // with two of its states).
    assert_eq!(events().len(), 17);
}

#[test]
fn every_frame_round_trips() {
    for f in frames() {
        let bytes = encode_frame(&f).expect("encodes");
        let (back, used) = decode_frame(&bytes).expect("decodes");
        assert_eq!(used, bytes.len());
        assert_eq!(back, f);
        assert_eq!(decode_message(&bytes[4..]).unwrap(), f);
    }
}

#[test]
fn requests_name_their_account() {
    for r in requests() {
        let name = request_name(&r);
        let expect_account = !matches!(
            name,
            "Id" | "Capabilities"
                | "DataSheet"
                | "Accounts"
                | "BeginSignIn"
                | "CompleteSignIn"
                | "SignInWithPassword"
                | "ContinueSignIn"
                | "SsoOptions"
                | "BeginSsoSignIn"
                | "FactoryId"
                | "FactoryCreate"
                | "FactoryRemoveProfile"
                | "FactoryProfiles"
        );
        assert_eq!(r.account().is_some(), expect_account, "{name}");
    }
}

#[test]
fn truncated_and_damaged_frames_never_panic() {
    for f in frames() {
        let bytes = encode_frame(&f).unwrap();
        for cut in 0..bytes.len() {
            // A prefix is never a whole frame.
            assert!(
                decode_frame(&bytes[..cut]).is_err(),
                "prefix {cut} of {}",
                frame_name(&f)
            );
        }
        for i in 0..bytes.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut b = bytes.clone();
                b[i] ^= flip;
                let _ = decode_frame(&b);
                if i >= 4 {
                    let _ = decode_message(&b[4..]);
                }
            }
        }
    }
}

#[test]
fn random_input_never_panics() {
    // xorshift: the same inputs on every run.
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20_000 {
        let len = (next() % 300) as usize;
        let mut buf: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = decode_message(&buf);
        // With a plausible length prefix, so the payload decoder is reached.
        if buf.len() >= 4 {
            let payload = u32::try_from(buf.len() - 4).unwrap();
            buf[..4].copy_from_slice(&payload.to_be_bytes());
            let _ = decode_frame(&buf);
        }
    }
}

#[test]
fn the_frame_limit_holds() {
    // A length above the limit is refused from the header alone.
    let mut head = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes().to_vec();
    head.extend_from_slice(&[0; 8]);
    assert!(matches!(decode_frame(&head), Err(WireError::TooLarge(_))));
    assert!(matches!(
        decode_frame(&0u32.to_be_bytes()),
        Err(WireError::Malformed(_))
    ));
    assert!(matches!(decode_frame(&[0, 0]), Err(WireError::Incomplete)));
    assert!(matches!(
        decode_message(&vec![0; MAX_FRAME_BYTES + 1]),
        Err(WireError::TooLarge(_))
    ));
    // A frame that does not fit cannot be encoded.
    let big = Frame::Response {
        id: 1,
        response: Response::Text("x".repeat(MAX_FRAME_BYTES)),
    };
    assert!(matches!(encode_frame(&big), Err(WireError::TooLarge(_))));
    // Trailing bytes and oversized chunks are malformed.
    let mut ok = encode_frame(&Frame::Shutdown).unwrap();
    ok.push(0);
    let len = ((ok.len() - 4) as u32).to_be_bytes();
    ok[..4].copy_from_slice(&len);
    assert!(matches!(decode_frame(&ok), Err(WireError::Malformed(_))));
    let many = Frame::Data {
        id: 1,
        data: Data::People(vec![Person::default(); 1001]),
    };
    let bytes = encode_frame(&many).unwrap();
    assert!(matches!(decode_frame(&bytes), Err(WireError::Malformed(_))));
    let fine = Frame::Data {
        id: 1,
        data: Data::People(vec![Person::default(); CHUNK_ITEMS]),
    };
    assert!(decode_frame(&encode_frame(&fine).unwrap()).is_ok());
}

#[test]
fn a_huge_claimed_length_costs_nothing() {
    // An empty list ends in its length byte (0); claim 2^62 items instead.
    let mut payload = encode_frame(&Frame::Data {
        id: 0,
        data: Data::People(Vec::new()),
    })
    .unwrap()[4..]
        .to_vec();
    assert_eq!(payload.pop(), Some(0));
    payload.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x40]);
    assert!(decode_message(&payload).is_err());
}

#[test]
fn a_password_is_not_printed() {
    let r = Request::SignInWithPassword {
        user: "@demo:example.invalid".into(),
        password: Redacted("demo-password".into()),
        kind: AccountKind::Personal,
    };
    assert!(!format!("{r:?}").contains("demo-password"));
    let f = Frame::Request { id: 1, request: r };
    assert!(!format!("{f:?}").contains("demo-password"));
}

#[test]
fn nested_lists_are_bounded_so_a_small_frame_cannot_become_a_huge_one_in_memory() {
    use whinchat_ipc::wire::MAX_NESTED_ITEMS;
    let refused = |f: &Frame| {
        let bytes = encode_frame(f).unwrap();
        assert!(bytes.len() < MAX_FRAME_BYTES);
        matches!(decode_frame(&bytes), Err(WireError::Malformed(_)))
    };
    let over = MAX_NESTED_ITEMS + 1;
    // A message with a flood of empty attachment names: one byte each on the wire.
    let mut m = message();
    m.attachments = vec![String::new(); over];
    let data = |d| Frame::Data { id: 1, data: d };
    assert!(refused(&data(Data::Messages(vec![m.clone()]))));
    // Spread over many messages of one chunk.
    let mut small = message();
    small.attachments = vec![String::new(); 100];
    small.reactions = vec![Reaction::default(); 100];
    assert!(refused(&data(Data::Messages(vec![small.clone(); 100]))));
    // The same in an event, in reactions, in an answer's top-level lists.
    let mut e = message();
    e.reactions = vec![Reaction::default(); over];
    assert!(refused(&data(Data::Event(WireEvent::Event(
        Event::Message(e)
    )))));
    assert!(refused(&data(Data::Event(WireEvent::Event(
        Event::ReactionsChanged {
            conversation: conv(),
            message: msg_id(),
            reactions: vec![Reaction::default(); over],
        }
    )))));
    let resp = |r| Frame::Response { id: 1, response: r };
    assert!(refused(&resp(Response::Strings(vec![String::new(); over]))));
    assert!(refused(&resp(Response::VerificationEmojis(vec![
        VerificationEmoji::default();
        over
    ]))));
    // Requests carry lists too.
    assert!(refused(&Frame::Request {
        id: 1,
        request: Request::EditMessage {
            account: acc(),
            conversation: conv(),
            message: msg_id(),
            text: String::new(),
            mentions: vec![Mention::default(); over],
        },
    }));
    // What is within the bound still decodes: a normal chunk and a full list.
    assert!(decode_frame(&encode_frame(&data(Data::Messages(vec![small; 50]))).unwrap()).is_ok());
    let full = resp(Response::Strings(vec![String::new(); MAX_NESTED_ITEMS]));
    assert!(decode_frame(&encode_frame(&full).unwrap()).is_ok());
}

#[test]
fn the_lists_of_spaces_rooms_and_sign_in_options_are_bounded_too() {
    use whinchat_ipc::wire::MAX_NESTED_ITEMS;
    let refused = |f: &Frame| {
        let bytes = encode_frame(f).unwrap();
        assert!(bytes.len() < MAX_FRAME_BYTES);
        matches!(decode_frame(&bytes), Err(WireError::Malformed(_)))
    };
    let accepted = |f: &Frame| decode_frame(&encode_frame(f).unwrap()).is_ok();
    let resp = |r| Frame::Response { id: 1, response: r };
    let over = MAX_NESTED_ITEMS + 1;
    let space = |parents: usize, children: usize| Space {
        id: ConversationId(String::new()),
        name: String::new(),
        parents: vec![ConversationId(String::new()); parents],
        children: vec![ConversationId(String::new()); children],
        invited: false,
    };
    let room = |via: usize| SpaceRoom {
        id: ConversationId(String::new()),
        name: String::new(),
        topic: None,
        kind: SpaceChildKind::Room,
        joined_members: 0,
        joined: false,
        suggested: false,
        via: vec![String::new(); via],
    };
    // Many empty spaces, one space with a flood of empty ids, parents as well.
    assert!(refused(&resp(Response::Spaces(vec![space(0, 0); over]))));
    assert!(refused(&resp(Response::Spaces(vec![space(0, over)]))));
    assert!(refused(&resp(Response::Spaces(vec![space(over, 0)]))));
    assert!(refused(&resp(Response::SpaceRooms(vec![room(0); over]))));
    assert!(refused(&resp(Response::SpaceRooms(vec![room(over)]))));
    assert!(refused(&resp(Response::SsoOptions(SsoOptions {
        password: true,
        sso: true,
        providers: vec![
            IdentityProvider {
                id: String::new(),
                name: String::new()
            };
            over
        ],
    }))));
    assert!(refused(&Frame::Request {
        id: 1,
        request: Request::JoinSpaceRoom {
            account: acc(),
            room: conv(),
            via: vec![String::new(); over],
        },
    }));
    // A realistic answer is fine.
    assert!(accepted(&resp(Response::Spaces(vec![space(2, 300); 20]))));
    assert!(accepted(&resp(Response::SpaceRooms(vec![room(3); 500]))));
    assert!(accepted(&resp(Response::Spaces(vec![
        space(0, 0);
        MAX_NESTED_ITEMS
    ]))));
}

/// The bytes of a document with one line that holds `depth` nested `Bold` spans around an empty
/// text. Built by hand: serialising such a value would recurse as deeply as reading it.
fn deep_document(depth: usize) -> Vec<u8> {
    // blocks: one; `Block::Line`; its spans: one.
    let mut bytes = vec![1, 0, 1];
    for _ in 0..depth {
        // `Inline::Bold` with one child.
        bytes.extend_from_slice(&[2, 1]);
    }
    // `Inline::Text("")`.
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

#[test]
fn a_deeply_nested_document_is_an_error_and_not_a_stack_overflow() {
    // Normal nesting reads as before.
    let ok: Document = postcard::from_bytes(&deep_document(3)).unwrap();
    assert_eq!(ok.node_count(), 5);
    // `depth` spans around a text are `depth + 1` levels.
    let limit = whinchat_protocol::richtext::MAX_NESTING;
    assert!(postcard::from_bytes::<Document>(&deep_document(limit - 1)).is_ok());
    // Past the limit: an error, however deep (about 200 KB of input, far below the frame limit).
    for depth in [limit, 1_000, 100_000] {
        assert!(
            postcard::from_bytes::<Document>(&deep_document(depth)).is_err(),
            "{depth}"
        );
    }
    // As the format of a message to send: the frame is refused.
    let mut message = vec![0, 0, 0, 1];
    message.extend_from_slice(&deep_document(100_000));
    assert!(postcard::from_bytes::<OutgoingMessage>(&message).is_err());
    // The seeds of the fuzz target `wire_message`: a whole frame, nested a little and too much.
    let ok = include_bytes!("../../../fuzz/seeds/wire_message/nested_format_ok.bin");
    let deep = include_bytes!("../../../fuzz/seeds/wire_message/nested_format_deep.bin");
    assert!(decode_message(ok).is_ok());
    assert!(matches!(decode_message(deep), Err(WireError::Malformed(_))));
}

#[test]
fn call_messages_are_bounded_on_the_wire() {
    use whinchat_protocol::calls::{MAX_CALL_TEXT, MAX_ICE_SERVERS, MAX_SIGNAL_BYTES};
    let refused = |f: &Frame| {
        let bytes = encode_frame(f).unwrap();
        assert!(bytes.len() < MAX_FRAME_BYTES);
        matches!(decode_frame(&bytes), Err(WireError::Malformed(_)))
    };
    let accepted = |f: &Frame| decode_frame(&encode_frame(f).unwrap()).is_ok();
    let signal = |text: usize| Frame::Request {
        id: 1,
        request: Request::SendCallSignal {
            account: acc(),
            call: CallId("k".into()),
            peer: "s1".into(),
            signal: CallSignal::Offer("x".repeat(text)),
        },
    };
    assert!(accepted(&signal(MAX_SIGNAL_BYTES)));
    assert!(refused(&signal(MAX_SIGNAL_BYTES + 1)));
    let event = |peer: usize| Frame::Data {
        id: 1,
        data: Data::Event(WireEvent::Event(Event::Call(CallEvent::PeerLeft {
            call: CallId("k".into()),
            peer: "p".repeat(peer),
        }))),
    };
    assert!(accepted(&event(MAX_CALL_TEXT)));
    assert!(refused(&event(MAX_CALL_TEXT + 1)));
    // The marker of a call through a media server is the last variant of `CallEvent` and travels
    // like the others.
    let marker = |len: usize| Frame::Data {
        id: 1,
        data: Data::Event(WireEvent::Event(Event::Call(CallEvent::MediaServer {
            call: CallId("k".repeat(len)),
        }))),
    };
    assert!(accepted(&marker(MAX_CALL_TEXT)));
    assert!(refused(&marker(MAX_CALL_TEXT + 1)));
    let notice = |peer: usize| Frame::Data {
        id: 1,
        data: Data::Event(WireEvent::Event(Event::Call(CallEvent::Notice(
            CallNotice {
                conversation: conv(),
                kind: CallKind::Audio,
                peer: "p".repeat(peer),
                what: NoticeKind::Ringing,
            },
        )))),
    };
    assert!(accepted(&notice(MAX_CALL_TEXT)));
    assert!(refused(&notice(MAX_CALL_TEXT + 1)));
    let servers = |n: usize| Frame::Response {
        id: 1,
        response: Response::IceServers(vec![
            IceServer {
                urls: vec!["stun:s.example.invalid:3478".into()],
                username: None,
                credential: None,
            };
            n
        ]),
    };
    assert!(accepted(&servers(MAX_ICE_SERVERS)));
    assert!(refused(&servers(MAX_ICE_SERVERS + 1)));
    let mut info = call_info();
    info.peer = "x".repeat(MAX_CALL_TEXT + 1);
    assert!(refused(&Frame::Response {
        id: 1,
        response: Response::CallInfo(info),
    }));
}
